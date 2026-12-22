use super::*;
use gpui_kit::test::TestWindowExt as _;

fn slider_bounds(
    app: &gpui_kit::Entity<App>,
    cx: &mut gpui_kit::App,
    index: usize,
) -> gpui_kit::Bounds<gpui_kit::Pixels> {
    app.read(cx)
        .state_for_test()
        .read(cx)
        .bounds
        .adjustment_sliders[index]
        .get()
        .expect("the adjusted track is laid out")
}

fn one_delta_drag_track(
    window: &mut gpui_kit::Window,
    bounds: gpui_kit::Bounds<gpui_kit::Pixels>,
    fraction: f32,
    cx: &mut gpui_kit::App,
) {
    let y = bounds.origin.y + bounds.size.height / 2.0;
    let start_x = bounds.origin.x + gpui_kit::px(4.0);
    let end_x = bounds.origin.x + gpui_kit::px(f32::from(bounds.size.width) * fraction);
    let _ = window.dispatch_event(
        gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
            button: gpui_kit::MouseButton::Left,
            position: gpui_kit::point(start_x, y),
            ..Default::default()
        }),
        cx,
    );
    let _ = window.dispatch_event(
        gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
            position: gpui_kit::point((start_x + end_x) / 2.0, y),
            pressed_button: Some(gpui_kit::MouseButton::Left),
            modifiers: gpui_kit::Modifiers::default(),
        }),
        cx,
    );
    let _ = window.dispatch_event(
        gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
            position: gpui_kit::point(end_x, y),
            pressed_button: Some(gpui_kit::MouseButton::Left),
            modifiers: gpui_kit::Modifiers::default(),
        }),
        cx,
    );
    let _ = window.dispatch_event(
        gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
            button: gpui_kit::MouseButton::Left,
            position: gpui_kit::point(end_x, y),
            click_count: 1,
            ..Default::default()
        }),
        cx,
    );
    window.render_frame(cx);
}

#[gpui_kit::test]
fn adjustment_slider_drag_commits_exactly_one_history_entry(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Adjustments;
            });
        });
        window.render_frame(cx);

        let before = super::canvas_input::history_cursor(&content, cx);
        let bright = slider_bounds(&content, cx, 0);
        one_delta_drag_track(window, bright, 0.9, cx);
        let after = super::canvas_input::history_cursor(&content, cx);
        assert_eq!(
            after,
            before + 1,
            "a full adjustment drag commits exactly one undo entry (before={before} after={after})"
        );
    })
    .expect("test window remains open");
}

fn drag_track(
    window: &mut gpui_kit::Window,
    bounds: gpui_kit::Bounds<gpui_kit::Pixels>,
    fraction: f32,
    cx: &mut gpui_kit::App,
) {
    let x = bounds.origin.x + gpui_kit::px(f32::from(bounds.size.width) * fraction);
    let y = bounds.origin.y + bounds.size.height / 2.0;
    let _ = window.dispatch_event(
        gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
            button: gpui_kit::MouseButton::Left,
            position: gpui_kit::point(x, y),
            ..Default::default()
        }),
        cx,
    );
    let _ = window.dispatch_event(
        gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
            button: gpui_kit::MouseButton::Left,
            position: gpui_kit::point(x, y),
            click_count: 1,
            ..Default::default()
        }),
        cx,
    );
    window.render_frame(cx);
}

/// The panel's Bright track writes the selected layer's basic adjustment
/// through core history, and Reset clears it again.
#[gpui_kit::test]
fn adjustments_panel_slider_writes_the_layer_adjustment(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        // The dock shows the panel once the Adjustments tab is active.
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Adjustments;
            });
        });
        window.render_frame(cx);

        let bright = slider_bounds(&content, cx, 0);
        drag_track(window, bright, 0.25, cx);
        let value = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .adjustment_brightness;
        assert_eq!(
            value, -50.0,
            "a press at 25 % of the centre-origin track writes -50"
        );

        let contrast = slider_bounds(&content, cx, 1);
        drag_track(window, contrast, 0.75, cx);
        let state = content.read(cx).state_for_test();
        assert_eq!(state.read(cx).adjustment_contrast, 50.0);
        assert_eq!(
            state.read(cx).adjustment_brightness,
            -50.0,
            "dragging another channel keeps the first one"
        );

        let reset = window.find("adj-reset").bounds().center();
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: reset,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: reset,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let state = content.read(cx).state_for_test();
        assert_eq!(
            state.read(cx).adjustment_brightness,
            0.0,
            "Reset clears Bright"
        );
        assert_eq!(
            state.read(cx).adjustment_contrast,
            0.0,
            "Reset clears Contrast"
        );
    })
    .expect("test window remains open");
}

/// Clicking the thumb overhang above the 4px track line jumps the slider
/// too: the hitbox covers the visible 12px thumb, not just the line.
#[gpui_kit::test]
fn clicking_the_thumb_overhang_jumps_the_slider(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Adjustments;
            });
        });
        window.render_frame(cx);
        let bright = slider_bounds(&content, cx, 0);
        let x = bright.origin.x + gpui_kit::px(f32::from(bright.size.width) * 0.25);
        // 4px above the stored 4px-tall track bounds: inside the thumb
        // overhang, outside the old line-only hitbox.
        let y = bright.origin.y - gpui_kit::px(4.0);
        let position = gpui_kit::point(x, y);
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position,
                ..Default::default()
            }),
            cx,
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
        window.render_frame(cx);
        let value = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .adjustment_brightness;
        assert_eq!(
            value, -50.0,
            "a press in the thumb overhang jumps the track to 25%"
        );
    })
    .expect("test window remains open");
}

/// The five not-yet-built adjustment groups are headers that open. Each one
/// reveals its In Development card, and opening a group is
/// independent of the others.
#[gpui_kit::test]
fn undeveloped_adjustment_groups_open_their_in_development_card(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        // The dock shows the panel once the Adjustments tab is active.
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Adjustments;
            });
        });
        window.render_frame(cx);
        assert!(
            window.try_find("adj-card-adj-tone-curve").is_none(),
            "a collapsed group shows its header only"
        );

        window.click("adj-tone-curve", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("adj-card-adj-tone-curve").is_some(),
            "the header opens the In Development card"
        );
        let card = window.find("adj-card-adj-tone-curve");
        let height = f32::from(card.bounds().size.height);
        assert!(
            height > 60.0,
            "the expanded card is a real block, not a clipped row: {height}"
        );

        window.click("adj-hsl-color", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("adj-card-adj-tone-curve").is_some()
                && window.try_find("adj-card-adj-hsl-color").is_some(),
            "opening one group leaves the other group's state alone"
        );

        window.click("adj-tone-curve", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("adj-card-adj-tone-curve").is_none(),
            "the header closes the group again"
        );
        assert!(
            window.try_find("adj-card-adj-hsl-color").is_some(),
            "closing one group does not close the other"
        );
        let open = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .open_adjustment_sections
            .clone();
        assert_eq!(
            open,
            vec!["adj-hsl-color".to_string()],
            "the panel keeps only the group still expanded"
        );
    })
    .expect("test window remains open");
}

/// A click focuses a track, and from there the arrows step one point and
/// Home/End reach the -100/+100 ends the pointer path maps to.
#[gpui_kit::test]
fn the_adjustment_tracks_answer_arrow_keys(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Adjustments;
            });
        });
        window.render_frame(cx);

        let bounds = window.find("adj-bright-track").bounds();
        window.click_at(
            "adj-bright-track",
            gpui_kit::point(
                gpui_kit::px(f32::from(bounds.size.width) * 0.5),
                gpui_kit::px(f32::from(bounds.size.height) * 0.5),
            ),
            cx,
        );
        window.render_frame(cx);
        let centre = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .adjustment_brightness;
        assert!(
            centre.abs() <= 2.0,
            "the click that focuses the track sits at its centre, got {centre}"
        );

        window.press("right", cx);
        window.press("up", cx);
        let raised = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .adjustment_brightness;
        assert!(
            (raised - centre - 2.0).abs() <= 0.01,
            "arrows step the channel up by two points, got {raised} from {centre}"
        );

        window.press("home", cx);
        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .adjustment_brightness,
            -100.0,
            "Home drives Bright to its low end"
        );
        window.press("end", cx);
        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .adjustment_brightness,
            100.0,
            "End drives Bright to its high end"
        );

        let bounds = window.find("adj-saturate-track").bounds();
        window.click_at(
            "adj-saturate-track",
            gpui_kit::point(
                gpui_kit::px(f32::from(bounds.size.width) * 0.5),
                gpui_kit::px(f32::from(bounds.size.height) * 0.5),
            ),
            cx,
        );
        window.render_frame(cx);
        window.press("end", cx);
        let state = content.read(cx).state_for_test();
        assert_eq!(
            state.read(cx).adjustment_saturation,
            100.0,
            "the second channel has its own handle"
        );
        assert_eq!(
            state.read(cx).adjustment_brightness,
            100.0,
            "stepping Saturate leaves Bright where End put it"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn dragging_one_adjustment_track_leaves_its_siblings_alone(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.gpu_viewport.force_healthy_for_test();
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Adjustments;
            });
        });
        window.render_frame(cx);
        let bounds = slider_bounds(&content, cx, 0);
        let y = bounds.origin.y + bounds.size.height / 2.0;
        let at = |fraction: f32| {
            gpui_kit::point(
                bounds.origin.x + gpui_kit::px(f32::from(bounds.size.width) * fraction),
                y,
            )
        };
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: at(0.5),
                ..Default::default()
            }),
            cx,
        );
        // Flush the press, then move with a frame between so the first sibling writes.
        let _ = window.simulate_next_frame(cx);
        window.render_frame(cx);
        for fraction in [0.7, 0.8] {
            let _ = window.dispatch_event(
                gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                    position: at(fraction),
                    ..Default::default()
                }),
                cx,
            );
            let _ = window.simulate_next_frame(cx);
            window.render_frame(cx);
        }
        {
            let state = content.read(cx).state_for_test().read(cx);
            assert!(
                state.adjustment_brightness > 20.0,
                "Bright follows its own drag: {}",
                state.adjustment_brightness
            );
            assert_eq!(state.adjustment_contrast, 0.0, "Contrast must not move");
            assert_eq!(state.adjustment_saturation, 0.0, "Saturate must not move");
        }
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: at(0.8),
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
    })
    .expect("test window remains open");
}

/// Pointer moves during a drag show a preview without touching core; the
/// release commits once. A drag at the current value composites nothing.
#[gpui_kit::test]
fn slider_moves_coalesce_to_one_composite_per_frame(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let mut initial_composites = 0;
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Adjustments;
            });
        });
        window.render_frame(cx);
        let bounds = slider_bounds(&content, cx, 0);
        let before = content.read(cx).full_composites_for_test();
        let y = bounds.origin.y + bounds.size.height / 2.0;
        let at = |fraction: f32| {
            gpui_kit::point(
                bounds.origin.x + gpui_kit::px(f32::from(bounds.size.width) * fraction),
                y,
            )
        };
        let down = |window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, fraction: f32| {
            let _ = window.dispatch_event(
                gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                    button: gpui_kit::MouseButton::Left,
                    position: at(fraction),
                    ..Default::default()
                }),
                cx,
            );
        };
        let mov = |window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, fraction: f32| {
            let _ = window.dispatch_event(
                gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                    position: at(fraction),
                    ..Default::default()
                }),
                cx,
            );
        };
        let up = |window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, fraction: f32| {
            let _ = window.dispatch_event(
                gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                    button: gpui_kit::MouseButton::Left,
                    position: at(fraction),
                    click_count: 1,
                    ..Default::default()
                }),
                cx,
            );
        };
        down(window, cx, 0.60);
        mov(window, cx, 0.70);
        mov(window, cx, 0.75);
        window.render_frame(cx);
        // The coalesced value lands on the frame after the callback runs.
        let _ = window.simulate_next_frame(cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).full_composites_for_test(),
            before,
            "during the drag the preview patches; core is not recomposited"
        );
        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .adjustment_brightness,
            50.0,
            "the thumb follows the preview before any commit"
        );
        initial_composites = before;
        up(window, cx, 0.75);
        window.render_frame(cx);
    })
    .expect("test window remains open");
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let _ = window.simulate_next_frame(cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).full_composites_for_test(),
            initial_composites + 1,
            "the release commits the previewed value exactly once"
        );
        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .adjustment_brightness,
            50.0,
            "the committed value survives the release"
        );
        // A drag at the current value must not composite.
        let still = content.read(cx).full_composites_for_test();
        let bounds = slider_bounds(&content, cx, 0);
        let y = bounds.origin.y + bounds.size.height / 2.0;
        let same = gpui_kit::point(
            bounds.origin.x + gpui_kit::px(f32::from(bounds.size.width) * 0.75),
            y,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: same,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: same,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: same,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).full_composites_for_test(),
            still,
            "a move at the current value is a no-op for the canvas"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn opening_a_modal_during_slider_drag_stops_later_pointer_updates(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Adjustments;
            });
        });
        window.render_frame(cx);

        let bounds = slider_bounds(&content, cx, 0);
        let y = bounds.origin.y + bounds.size.height / 2.0;
        let at = |fraction: f32| {
            gpui_kit::point(
                bounds.origin.x + gpui_kit::px(f32::from(bounds.size.width) * fraction),
                y,
            )
        };
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: at(0.60),
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let _ = window.simulate_next_frame(cx);
        window.render_frame(cx);
        let value_before_modal = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .adjustment_brightness;
        assert!(
            value_before_modal > 0.0,
            "the press starts a real slider drag"
        );

        window.press("ctrl-n", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            Some(crate::state::DialogId::NewDocument),
            "the global shortcut opens a modal while the pointer is captured"
        );

        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: at(0.25),
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let _ = window.simulate_next_frame(cx);
        window.render_frame(cx);
        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .adjustment_brightness,
            value_before_modal,
            "a captured slider move must not change the document behind a modal"
        );

        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: at(0.25),
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
    })
    .expect("test window remains open");
}

/// With no document open the panel shows the centered "No image open" state
/// instead of the Selected Layer box, the Basic sliders and the coming-soon
/// cards - the same no-document branch the Properties panel already mounts.
#[gpui_kit::test]
fn adjustments_panel_shows_the_no_image_state_without_a_document(
    cx: &mut gpui_kit::TestAppContext,
) {
    let (window, content) = mount_app(cx, None, None);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Adjustments;
            });
        });
        window.render_frame(cx);

        assert!(
            window.try_find("adjustments-no-image").is_some(),
            "the panel mounts its no-image state without a document"
        );
        assert!(
            window.try_find("adj-reset").is_none(),
            "the Basic section stays off while no document is open"
        );
    })
    .expect("test window remains open");
}

/// With a document but no selected layer, the panel shows its empty-selection state.
#[gpui_kit::test]
fn adjustments_panel_shows_the_no_selection_state(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Adjustments;
            });
            app.deselect_all_layers(cx);
        });
        window.render_frame(cx);

        assert!(
            window.try_find("adjustments-no-selection").is_some(),
            "the panel mounts its empty-selection state"
        );
        assert!(
            window.try_find("adj-reset").is_none(),
            "the Basic section stays off without a selected layer"
        );
    })
    .expect("test window remains open");
}

/// Opening accordions past the panel's height makes the column scroll: a wheel
/// over the panel moves the sections up while their x positions stay put, so
/// the scrollbar never shifts the layout sideways.
#[gpui_kit::test]
fn expanded_adjustment_sections_scroll_under_the_wheel(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Adjustments;
                state.open_adjustment_sections = vec![
                    "adj-tone-curve".to_string(),
                    "adj-hsl-color".to_string(),
                    "adj-color-grading".to_string(),
                    "adj-detail".to_string(),
                ];
            });
        });
        window.render_frame(cx);

        let last = window.find("adj-lens-corrections").bounds();
        let panel = window.find("inspector-body-adjustments").bounds();
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::Scroll(gpui_kit::ScrollEvent {
                position: panel.center(),
                delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
                    gpui_kit::px(0.),
                    gpui_kit::px(-160.),
                )),
                modifiers: Default::default(),
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);

        let scrolled = window.find("adj-lens-corrections").bounds();
        assert!(
            scrolled.origin.y < last.origin.y,
            "the wheel must scroll the expanded column up: {last:?} -> {scrolled:?}"
        );
        assert_eq!(
            scrolled.origin.x, last.origin.x,
            "scrolling must not shift the sections sideways"
        );
    })
    .expect("test window remains open");
}

/// A live write to a captured layer makes the in-flight brightness preview
/// stale. The preview is dropped, but the drag and its newest value stay, so
/// the release still commits that value once.
#[gpui_kit::test]
fn live_write_drops_a_stale_brightness_preview_and_keeps_the_drag(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Adjustments;
            });
        });
        window.render_frame(cx);
        let bounds = slider_bounds(&content, cx, 0);
        let y = bounds.origin.y + bounds.size.height / 2.0;
        let at = |fraction: f32| {
            gpui_kit::point(
                bounds.origin.x + gpui_kit::px(f32::from(bounds.size.width) * fraction),
                y,
            )
        };
        let layer_id = content.update(cx, |app, cx| {
            app.selected_layer(cx)
                .expect("the fixture has a selected layer")
                .1
                .id
        });
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: at(0.60),
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: at(0.70),
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert!(
            content.read(cx).slider_preview.is_some(),
            "the drag started a preview"
        );
        // The frame callback has already run when the live write arrives.
        // The harness does not drive on_next_frame, so mark it finished.
        content.update(cx, |app, _| app.slider_frame_pending = false);
        let generation = content.read(cx).slider_preview_job_generation;
        content.update(cx, |app, cx| {
            app.invalidate_slider_preview_for(&layer_id, cx);
        });
        assert_ne!(
            content.read(cx).slider_preview_job_generation,
            generation,
            "the in-flight preview job is invalidated"
        );
        assert!(
            content.read(cx).slider_preview.is_none(),
            "the stale preview is dropped"
        );
        assert!(
            content.read(cx).slider_dragging,
            "the drag survives the live write"
        );
        assert_eq!(
            content.read(cx).pending_slider_update,
            Some(crate::app::slider::PendingSliderUpdate::Adjustment {
                channel: 0,
                value: 40.0,
            }),
            "the newest brightness value survives for the release"
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: at(0.70),
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert!(!content.read(cx).slider_dragging);
    })
    .expect("test window remains open");
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            assert_eq!(
                app.active_core_history_cursor_for_test(),
                Some(1),
                "the release commits the pending brightness once"
            );
            let (_, layer) = app
                .selected_layer_for_cursor(cx)
                .expect("layer stays selected");
            assert_eq!(
                layer
                    .basic_adjustment
                    .as_ref()
                    .map(|adjustment| adjustment.brightness),
                Some(40.0),
                "the release commits the value the live write superseded"
            );
        });
    })
    .expect("test window remains open");
}

/// After a live write invalidates the preview, a newer slider move applies
/// immediately and must supersede the retained value. Otherwise the release
/// commits the pre-invalidation value.
#[gpui_kit::test]
fn a_move_after_a_live_write_supersedes_the_retained_value(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Adjustments;
            });
        });
        window.render_frame(cx);
        let bounds = slider_bounds(&content, cx, 0);
        let y = bounds.origin.y + bounds.size.height / 2.0;
        let at = |fraction: f32| {
            gpui_kit::point(
                bounds.origin.x + gpui_kit::px(f32::from(bounds.size.width) * fraction),
                y,
            )
        };
        let layer_id = content.update(cx, |app, cx| {
            app.selected_layer(cx)
                .expect("the fixture has a selected layer")
                .1
                .id
        });
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: at(0.60),
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: at(0.70),
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert!(
            content.read(cx).slider_preview.is_some(),
            "the drag started a preview"
        );
        // The frame callback has already run when the live write arrives.
        // The harness does not drive on_next_frame, so mark it finished.
        content.update(cx, |app, _| app.slider_frame_pending = false);
        let generation = content.read(cx).slider_preview_job_generation;
        content.update(cx, |app, cx| {
            app.invalidate_slider_preview_for(&layer_id, cx);
        });
        assert_ne!(
            content.read(cx).slider_preview_job_generation,
            generation,
            "the in-flight preview job is invalidated"
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: at(0.80),
                ..Default::default()
            }),
            cx,
        );
        assert_ne!(
            content.read(cx).pending_slider_update,
            Some(crate::app::slider::PendingSliderUpdate::Adjustment {
                channel: 0,
                value: 40.0,
            }),
            "the newer move supersedes the retained value"
        );
        window.render_frame(cx);
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: at(0.80),
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert!(!content.read(cx).slider_dragging);
    })
    .expect("test window remains open");
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            assert_eq!(
                app.active_core_history_cursor_for_test(),
                Some(1),
                "the release commits the newest brightness once"
            );
            let (_, layer) = app
                .selected_layer_for_cursor(cx)
                .expect("layer stays selected");
            assert_eq!(
                layer
                    .basic_adjustment
                    .as_ref()
                    .map(|adjustment| adjustment.brightness),
                Some(60.0),
                "the committed value is the drag's newest value"
            );
        });
    })
    .expect("test window remains open");
}

/// The Selected Layer card reuses the shared thumbnail, badge included.
#[gpui_kit::test]
fn selected_layer_thumbnail_reuses_the_shared_layer_thumb(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Adjustments;
                state.selected_layer_type = Some("text".to_string());
            });
        });
        window.render_frame(cx);
        assert!(
            window.try_find("layer-text-badge").is_some(),
            "the adjustments thumbnail is the shared one, badge included"
        );
    })
    .expect("test window remains open");
}

/// Locked and non-raster layers refuse adjustments: no command, no history.
#[gpui_kit::test]
fn adjustments_refuse_locked_and_pixel_less_layers(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Adjustments;
            });
            let core = app.active_core_layer_ids_for_test()[0].clone();
            app.toggle_layer_locked(core, cx);
        });
        window.render_frame(cx);
        let before = super::canvas_input::history_cursor(&content, cx);
        let bright = slider_bounds(&content, cx, 0);
        one_delta_drag_track(window, bright, 0.9, cx);
        {
            let state = content.read(cx).state_for_test().read(cx);
            assert_eq!(
                state.adjustment_brightness, 0.0,
                "a locked layer keeps its adjustment"
            );
        }
        assert_eq!(
            super::canvas_input::history_cursor(&content, cx),
            before,
            "a locked layer writes no history"
        );

        content.update(cx, |app, cx| {
            let core = app.active_core_layer_ids_for_test()[0].clone();
            app.toggle_layer_locked(core, cx);
        });
        super::canvas_input::set_tool(&content, cx, ToolId::Shape, 1.0);
        window.render_frame(cx);
        let (w, h, _) = super::canvas_input::pixels(&content, cx);
        super::canvas_input::drag_doc(window, (w, h), (0.5, 0.5), (1.5, 1.5), cx);
        window.render_frame(cx);
        assert!(
            !content
                .read(cx)
                .state_for_test()
                .read(cx)
                .active_layer_has_pixels,
            "the Shape layer owns no pixel store"
        );
        let before = super::canvas_input::history_cursor(&content, cx);
        let bright = slider_bounds(&content, cx, 0);
        one_delta_drag_track(window, bright, 0.9, cx);
        {
            let state = content.read(cx).state_for_test().read(cx);
            assert_eq!(
                state.adjustment_brightness, 0.0,
                "a Shape layer has nothing to adjust"
            );
        }
        assert_eq!(
            super::canvas_input::history_cursor(&content, cx),
            before,
            "a Shape layer writes no history"
        );
    })
    .expect("test window remains open");
}

/// The lock gate reads the selected row's position, not its layer id.
#[gpui_kit::test]
fn adjustment_lock_follows_the_selected_row_not_its_id(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        let core = content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Adjustments;
            });
            app.duplicate_selected_layer_id(cx)
                .expect("a second pixel layer is duplicated")
        });
        content.update(cx, |app, cx| app.toggle_layer_locked(core, cx));
        window.render_frame(cx);
        let bright = slider_bounds(&content, cx, 0);
        one_delta_drag_track(window, bright, 0.9, cx);
        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .adjustment_brightness,
            0.0,
            "the locked duplicate refuses the adjustment"
        );
    })
    .expect("test window remains open");
}
