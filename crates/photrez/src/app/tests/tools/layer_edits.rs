//! Edits that reach the layer: adjustments, panel actions, the text option bar,
//! rasterize and the text stroke popover.

use super::*;

#[gpui_kit::test]
fn adjustment_sliders_brighten_the_composite_and_undo(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.inspector_tab = crate::state::InspectorTab::Adjustments;
            });
        });
        window.render_frame(cx);
        let before = content
            .read(cx)
            .active_composite_pixel_for_test(0, 0)
            .expect("composite pixel");
        let track = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .bounds
            .adjustment_sliders[0]
            .get()
            .expect("the Bright track is laid out");
        let mut press = |fraction: f32, cx: &mut gpui_kit::App| {
            let x = track.origin.x + gpui_kit::px(f32::from(track.size.width) * fraction);
            let y = track.origin.y + track.size.height / 2.0;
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
        };
        press(0.55, cx);
        let cursor_one = content.read(cx).active_core_history_cursor_for_test();
        press(0.60, cx);
        let cursor_two = content.read(cx).active_core_history_cursor_for_test();
        window.render_frame(cx);
        assert_eq!((cursor_one, cursor_two), (Some(1), Some(2)));
        let after = content
            .read(cx)
            .active_composite_pixel_for_test(0, 0)
            .expect("composite pixel");
        assert!(
            after[0] > before[0] && after[1] > before[1] && after[2] > before[2],
            "brightness must lighten the composite: {before:?} -> {after:?}"
        );
        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .adjustment_brightness,
            20.0
        );
        content.update(cx, |app, cx| {
            let stepped = app.step_history(true, cx).expect("undo one");
            assert!(stepped);
            assert_eq!(app.active_core_history_cursor_for_test(), Some(1));
            let (_, layer) = app.selected_layer_for_cursor(cx).unwrap();
            assert_eq!(
                layer
                    .basic_adjustment
                    .as_ref()
                    .map(|adjustment| adjustment.brightness)
                    .unwrap_or(0.0),
                10.0,
                "one undo restores +10"
            );
            let stepped = app.step_history(true, cx).expect("undo two");
            assert!(stepped);
            assert_eq!(app.active_core_history_cursor_for_test(), Some(0));
            let (_, layer) = app.selected_layer_for_cursor(cx).unwrap();
            assert_eq!(
                layer
                    .basic_adjustment
                    .as_ref()
                    .map(|adjustment| adjustment.brightness),
                None,
                "second undo clears the adjustment"
            );
        });
        assert_eq!(
            content
                .read(cx)
                .active_composite_pixel_for_test(0, 0)
                .expect("composite pixel"),
            before
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn properties_panel_actions_reach_the_selected_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("prop-flip-h").is_some(),
            "the properties panel mounts its live actions"
        );

        let flip = |cx: &mut gpui_kit::App| {
            content
                .update(cx, |app, cx| {
                    app.selected_layer_for_cursor(cx)
                        .map(|(_, layer)| layer.transform.flip_h)
                })
                .expect("selected layer")
        };
        assert!(!flip(cx));
        window.click("prop-flip-h", cx);
        assert!(flip(cx), "flip H toggles the layer transform");
        window.click("prop-flip-h", cx);
        assert!(!flip(cx), "flip H toggles back");

        content.update(cx, |app, cx| {
            app.nudge_selected_layer(12.0, -7.0, cx)
                .expect("nudge applies");
        });
        window.render_frame(cx);
        assert_eq!(
            content
                .read(cx)
                .selected_transform_for_test(cx)
                .map(|transform| (transform.0, transform.1)),
            Some((12.0, -7.0))
        );
        window.click("prop-reset", cx);
        assert_eq!(
            content
                .read(cx)
                .selected_transform_for_test(cx)
                .map(|transform| (transform.0, transform.1, transform.4)),
            Some((0.0, 0.0, 0.0)),
            "reset returns the layer to its origin"
        );
    })
    .expect("test window remains open");
}

/// The Quick row's five wired buttons: center on the canvas axes, fit the
/// canvas and rotate 90° either way. They ride the same history path as the
/// Move bar's align group, so every one of them is one undo step.
#[gpui_kit::test]
fn properties_panel_quick_actions_reach_the_selected_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        for id in [
            "prop-quick-center-h",
            "prop-quick-center-v",
            "prop-quick-fit-canvas",
            "prop-quick-rotate-ccw",
            "prop-quick-rotate-cw",
        ] {
            assert!(
                window.try_find(id).is_some(),
                "{id} mounts in the Quick row"
            );
        }
        let position = |cx: &mut gpui_kit::App| {
            content
                .read(cx)
                .selected_transform_for_test(cx)
                .map(|transform| (transform.0, transform.1))
        };
        let rotation_scale = |cx: &mut gpui_kit::App| {
            content
                .read(cx)
                .selected_layer_for_cursor(cx)
                .map(|(_, layer)| {
                    (
                        layer.transform.rotation,
                        layer.transform.scale_x,
                        layer.transform.scale_y,
                    )
                })
        };
        content.update(cx, |app, cx| {
            app.nudge_selected_layer(12.0, -7.0, cx)
                .expect("nudge applies");
        });
        window.render_frame(cx);

        window.click("prop-quick-center-h", cx);
        assert_eq!(
            position(cx),
            Some((0.0, -7.0)),
            "center H pins x to the canvas centre"
        );
        window.click("prop-quick-center-v", cx);
        assert_eq!(
            position(cx),
            Some((0.0, 0.0)),
            "center V pins y to the canvas centre"
        );

        content.update(cx, |app, cx| {
            app.nudge_selected_layer(12.0, -7.0, cx)
                .expect("nudge applies");
        });
        window.render_frame(cx);
        window.click("prop-quick-fit-canvas", cx);
        assert_eq!(position(cx), Some((0.0, 0.0)), "fit centres the layer");
        let (rotation, scale_x, scale_y) = rotation_scale(cx).expect("layer selected");
        assert_eq!(rotation, 0.0);
        assert_eq!(scale_x, 1.0, "a 2x1 layer on a 2x1 canvas fits at 1.0");
        assert_eq!(scale_y, 1.0);

        window.click("prop-quick-rotate-cw", cx);
        assert_eq!(rotation_scale(cx).expect("layer selected").0, 90.0);
        window.click("prop-quick-rotate-ccw", cx);
        assert_eq!(rotation_scale(cx).expect("layer selected").0, 0.0);
        window.click("prop-quick-rotate-ccw", cx);
        assert_eq!(rotation_scale(cx).expect("layer selected").0, -90.0);

        // A locked layer takes no quick action at all.
        let core_id = content
            .read(cx)
            .selected_layer_for_cursor(cx)
            .expect("selected layer")
            .1
            .id;
        content.update(cx, |app, cx| app.toggle_layer_locked(core_id, cx));
        window.render_frame(cx);
        window.click("prop-quick-rotate-cw", cx);
        assert_eq!(
            rotation_scale(cx).expect("layer selected").0,
            -90.0,
            "a locked layer ignores rotate CW"
        );
        window.click("prop-quick-fit-canvas", cx);
        assert_eq!(
            position(cx),
            Some((0.0, 0.0)),
            "a locked layer ignores fit to canvas"
        );
    })
    .expect("test window remains open");
}

/// Committing a rename at the name the layer already has changes nothing, so
/// it must not add a history row.
#[gpui_kit::test]
fn committing_the_same_layer_name_adds_no_history_entry(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Move, 1.0);
        let layer = content
            .read(cx)
            .selected_layer_for_cursor(cx)
            .expect("the fixture selects a layer")
            .1;
        let cursor_before = content
            .read(cx)
            .active_core_history_cursor_for_test()
            .expect("the fixture has history");
        content.update(cx, |app, cx| app.begin_rename_layer(layer.id, window, cx));
        window.render_frame(cx);
        content
            .update(cx, |app, cx| app.commit_rename_layer(cx))
            .expect("the rename commits");
        assert_eq!(
            content
                .read(cx)
                .active_core_history_cursor_for_test()
                .expect("the fixture has history"),
            cursor_before,
            "a rename at the current name must not add a history entry"
        );
    })
    .expect("test window remains open");
}

/// Repeating the font size a text layer already has must not add a history
/// row.
#[gpui_kit::test]
fn committing_the_same_text_size_adds_no_history_entry(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        drag_doc(window, (w, h), (0.5, 0.5), (0.5, 0.5), cx);
        tab_to_canvas(window, cx);
        window.press("a", cx);
        content.update(cx, |app, cx| {
            let _ = app.commit_text_edit(cx);
        });
        window.render_frame(cx);
        let size = content
            .read(cx)
            .selected_layer_for_cursor(cx)
            .expect("the committed text layer is selected")
            .1
            .text_data
            .expect("the layer is text")
            .font_size;
        let cursor_before = content
            .read(cx)
            .active_core_history_cursor_for_test()
            .expect("the fixture has history");
        content.update(cx, |app, cx| {
            app.set_text_font_size(size, cx)
                .expect("the size field commits");
        });
        assert_eq!(
            content
                .read(cx)
                .active_core_history_cursor_for_test()
                .expect("the fixture has history"),
            cursor_before,
            "a text size at the current value must not add a history entry"
        );
    })
    .expect("test window remains open");
}

/// Committing a text session whose buffer and payload did not change must not
/// add a history row.
#[gpui_kit::test]
fn committing_an_unchanged_text_session_adds_no_history_entry(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        drag_doc(window, (w, h), (0.5, 0.5), (0.5, 0.5), cx);
        tab_to_canvas(window, cx);
        window.press("a", cx);
        content.update(cx, |app, cx| {
            let _ = app.commit_text_edit(cx);
        });
        window.render_frame(cx);
        let layer = content
            .read(cx)
            .selected_layer_for_cursor(cx)
            .expect("the committed text layer is selected")
            .1;
        let layer_id = layer.id;
        let data = layer.text_data.expect("the layer is text");
        content.update(cx, |app, cx| {
            app.begin_text_edit(layer_id, 0.0, 0.0, data, cx);
        });
        let cursor_before = content
            .read(cx)
            .active_core_history_cursor_for_test()
            .expect("the fixture has history");
        content.update(cx, |app, cx| {
            let _ = app.commit_text_edit(cx);
        });
        assert_eq!(
            content
                .read(cx)
                .active_core_history_cursor_for_test()
                .expect("the fixture has history"),
            cursor_before,
            "an unchanged text commit must not add a history entry"
        );
    })
    .expect("test window remains open");
}

/// Renaming the Background turns it into a normal layer for save and the
/// panel, not only in the engine's private layer set.
#[gpui_kit::test]
fn renaming_the_background_clears_its_flags_in_the_replica(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 300, cx).expect("blank document");
        });
        window.render_frame(cx);
        let layer = content
            .read(cx)
            .selected_layer_for_cursor(cx)
            .expect("the Background is selected")
            .1;
        assert_eq!(layer.is_background, Some(true));
        content.update(cx, |app, cx| {
            app.begin_rename_layer(layer.id, window, cx);
            app.state_for_test().update(cx, |state, _| {
                state
                    .rename_layer
                    .as_mut()
                    .expect("the rename session is open")
                    .edit
                    .set_text_end("Renamed");
            });
            app.commit_rename_layer(cx).expect("the rename commits");
        });
        window.render_frame(cx);
        let renamed = content
            .read(cx)
            .selected_layer_for_cursor(cx)
            .expect("the renamed layer is selected")
            .1;
        assert_eq!(renamed.name, "Renamed");
        assert_eq!(
            renamed.is_background,
            Some(false),
            "the replica sees a normal layer"
        );
        assert_eq!(renamed.lock_position, Some(false));
        assert_eq!(renamed.lock_rotation, Some(false));
    })
    .expect("test window remains open");
}

fn lock_selected_layer(content: &Entity<App>, cx: &mut gpui_kit::App) {
    let core_id = content
        .read(cx)
        .selected_layer_for_cursor(cx)
        .expect("the fixture selects a layer")
        .1
        .id;
    content.update(cx, |app, cx| app.toggle_layer_locked(core_id, cx));
}

/// The option bar guards Flip against a locked layer. The Properties panel
/// repeats the same action, so it needs the same guard.
#[gpui_kit::test]
fn properties_flip_ignores_a_locked_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Move, 1.0);
        lock_selected_layer(&content, cx);
        window.render_frame(cx);
        let flipped = content
            .read(cx)
            .selected_layer_for_cursor(cx)
            .expect("selected layer")
            .1
            .transform
            .flip_h;
        assert!(!flipped, "the layer starts unflipped");
        window.click("prop-flip-h", cx);
        window.render_frame(cx);
        assert_eq!(
            content
                .read(cx)
                .selected_layer_for_cursor(cx)
                .expect("selected layer")
                .1
                .transform
                .flip_h,
            flipped,
            "a locked layer must not flip from the Properties panel"
        );
    })
    .expect("test window remains open");
}

/// Reset from the Properties panel must not move a locked layer.
#[gpui_kit::test]
fn properties_reset_ignores_a_locked_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Move, 1.0);
        content.update(cx, |app, cx| {
            app.nudge_selected_layer(12.0, -7.0, cx)
                .expect("nudge applies");
        });
        lock_selected_layer(&content, cx);
        window.render_frame(cx);
        window.click("prop-reset", cx);
        window.render_frame(cx);
        assert_eq!(
            content
                .read(cx)
                .selected_transform_for_test(cx)
                .map(|transform| (transform.0, transform.1)),
            Some((12.0, -7.0)),
            "a locked layer must not reset from the Properties panel"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn text_option_bar_edits_the_selected_layer_and_syncs_defaults(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    // Wide enough that the text bar keeps every control inline.
    let (window, content, _source) = mount_fixture_app_sized(cx, &directory, 1600.0);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        drag_doc(window, (w, h), (0.5, 0.5), (0.5, 0.5), cx);
        tab_to_canvas(window, cx);
        window.press("a", cx);
        content.update(cx, |app, cx| {
            let _ = app.commit_text_edit(cx);
        });
        window.render_frame(cx);
        assert!(
            window.try_find("opt-text-size").is_some(),
            "a text selection exposes the typography controls"
        );
        assert!(
            window.try_find("opt-text-rasterize").is_none(),
            "rasterize moved out of the option bar"
        );

        window.click("opt-text-size", cx);
        window.press("5", cx);
        window.press("0", cx);
        window.press("enter", cx);
        let data = content
            .read(cx)
            .text_layer_data_for_test()
            .expect("text data exists");
        assert_eq!(data.font_size, 50.0, "typed 50 replaces the resting 48");
        assert_eq!(
            content.read(cx).state_for_test().read(cx).text_font_size,
            50.0,
            "editing the layer syncs the next-text default"
        );

        window.click("opt-weight", cx);
        window.render_frame(cx);
        window.click("opt-weight-option-6", cx);
        window.click("opt-italic", cx);
        window.click("opt-underline", cx);
        window.click("opt-strikethrough", cx);
        window.click("opt-uppercase", cx);
        window.click("opt-align-center", cx);
        let data = content
            .read(cx)
            .text_layer_data_for_test()
            .expect("text data exists");
        assert_eq!(data.font_weight, 700.0);
        assert_eq!(
            data.font_style,
            photrez_core::document::layer_params::TextFontStyle::Italic
        );
        assert_eq!(
            data.align,
            photrez_core::document::layer_params::TextAlign::Center
        );
        assert_eq!(data.underline, Some(true));
        assert_eq!(data.strikethrough, Some(true));
        assert_eq!(data.uppercase, Some(true));
        {
            let state = content.read(cx).state_for_test().read(cx);
            assert_eq!(state.text_font_weight, 700.0);
            assert!(state.text_italic);
            assert_eq!(
                state.text_align,
                photrez_core::document::layer_params::TextAlign::Center
            );
            assert!(state.text_underline);
            assert!(state.text_strikethrough);
            assert!(state.text_uppercase);
        }

        // The host renders the text bitmap and hands it to RasterizeLayer,
        // which materializes it as the rasterized layer's canonical buffer.
        // Decorated text rasterizes through the same path as plain text. The
        // pre-fix failure was that both kinds rasterized metadata-only and
        // failed with MissingPixels.
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.open_menu = Some(crate::state::MenuId::Layer);
            });
        });
        window.render_frame(cx);
        window.click("menu-layer-rasterize", cx);
        window.render_frame(cx);
        let layer_type = content
            .update(cx, |app, cx| {
                app.selected_layer_for_cursor(cx)
                    .map(|(_, layer)| layer.layer_type)
            })
            .expect("selected layer");
        assert_eq!(
            layer_type,
            photrez_core::document::content::LayerType::Raster,
            "the decorated layer materializes as raster"
        );
    })
    .expect("test window remains open");
}

/// A supported text layer rasterizes with its host-rendered
/// bitmap materialized as the canonical buffer, and the document composites.
#[gpui_kit::test]
fn text_rasterize_materializes_pixels_and_composites(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        drag_doc(window, (w, h), (0.5, 0.5), (0.5, 0.5), cx);
        tab_to_canvas(window, cx);
        window.press("a", cx);
        content.update(cx, |app, cx| {
            let _ = app.commit_text_edit(cx);
        });
        window.render_frame(cx);

        content.update(cx, |app, cx| {
            app.rasterize_selected_layer(cx)
                .expect("a supported text layer rasterizes");
        });
        window.render_frame(cx);
        let (layer_type, store_pixels) = content.update(cx, |app, cx| {
            let (_, layer) = app.selected_layer_for_cursor(cx).expect("selected layer");
            let layer_type = layer.layer_type;
            let pixels = app
                .active_document
                .as_ref()
                .and_then(|doc| app.sessions.get(&doc.doc_id))
                .and_then(|session| {
                    let loaded = session.loaded_document();
                    let content = loaded.content_snapshot();
                    content
                        .layers
                        .iter()
                        .find(|l| l.id == layer.id)
                        .cloned()
                        .and_then(|l| {
                            loaded.document.get_layer(&l.id).map(|px| {
                                (
                                    px.width,
                                    px.height,
                                    px.to_row_major().len(),
                                    l.width,
                                    l.height,
                                )
                            })
                        })
                });
            (layer_type, pixels)
        });
        assert_eq!(
            layer_type,
            photrez_core::document::content::LayerType::Raster,
            "rasterize converts the parametric layer"
        );
        let (width, height, len, layer_w, layer_h) =
            store_pixels.expect("the rasterized layer carries pixels");
        assert_eq!(
            len,
            width as usize * height as usize * 4,
            "the materialized buffer matches its dims"
        );
        assert_eq!(
            (f64::from(width), f64::from(height)),
            (layer_w, layer_h),
            "the layer frame matches the materialized bitmap"
        );
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .status_error
                .is_none(),
            "a successful rasterize leaves no status error"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn text_stroke_popover_edits_the_layer_and_the_next_text_defaults(
    cx: &mut gpui_kit::TestAppContext,
) {
    use photrez_core::document::layer_params::TextStrokeAlign;

    let directory = TestDirectory::new();
    // Wide enough that the option bar lays every text control in reach.
    let (window, content, _source) = mount_fixture_app_sized(cx, &directory, 1600.0);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);

        // Draw mode: the popover drives the next-text defaults.
        assert!(
            window.try_find("opt-text-stroke").is_some(),
            "the text bar exposes the stroke pill"
        );
        assert!(
            window.try_find("opt-text-stroke-popover").is_none(),
            "the popover starts closed"
        );
        window.click("opt-text-stroke", cx);
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .text_stroke_popover_open,
            "the pill opens the popover"
        );
        assert!(
            window.try_find("opt-text-stroke-popover").is_some(),
            "the pill mounts the popover"
        );
        window.click("opt-text-stroke-toggle", cx);
        window.render_frame(cx);
        {
            let state = content.read(cx).state_for_test().read(cx);
            assert_eq!(state.text_stroke_width, 4.0, "the switch enables at 4");
            assert_eq!(
                state.text_stroke_align,
                TextStrokeAlign::Outside,
                "position starts outside"
            );
        }
        window.click("opt-text-stroke", cx);
        window.render_frame(cx);

        // The created layer inherits the popover's defaults. The session starts
        // empty, so type one character before committing.
        let (w, h, _) = pixels(&content, cx);
        drag_doc(window, (w, h), (0.5, 0.5), (0.5, 0.5), cx);
        tab_to_canvas(window, cx);
        window.press("a", cx);
        content.update(cx, |app, cx| {
            let _ = app.commit_text_edit(cx);
        });
        window.render_frame(cx);
        let data = content
            .read(cx)
            .text_layer_data_for_test()
            .expect("text data exists");
        assert_eq!(data.stroke.width, 4.0, "the new layer carries the width");
        assert_eq!(data.stroke.color, "#000000", "and the default colour");
        assert_eq!(data.stroke.align, Some(TextStrokeAlign::Outside));

        // Edit mode: the popover edits the selected layer.
        window.click("opt-text-stroke", cx);
        window.render_frame(cx);
        window.click("opt-text-stroke-width", cx);
        for digit in ["9", "9", "9"] {
            window.press(digit, cx);
        }
        window.press("enter", cx);
        window.render_frame(cx);
        let data = content
            .read(cx)
            .text_layer_data_for_test()
            .expect("text data exists");
        assert_eq!(data.stroke.width, 100.0, "width clamps to 100");
        assert_eq!(
            content.read(cx).state_for_test().read(cx).text_stroke_width,
            100.0,
            "editing the layer syncs the next-text width"
        );

        window.click("opt-text-stroke-width", cx);
        window.press("0", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        let data = content
            .read(cx)
            .text_layer_data_for_test()
            .expect("text data exists");
        assert_eq!(data.stroke.width, 1.0, "the field floors at 1, not 0");

        window.click("opt-text-stroke-inc", cx);
        window.render_frame(cx);
        let data = content
            .read(cx)
            .text_layer_data_for_test()
            .expect("text data exists");
        assert_eq!(data.stroke.width, 2.0, "the stepper adds one");

        let bounds = window.find("opt-text-stroke-slider").bounds();
        let width = f32::from(bounds.size.width);
        let height = f32::from(bounds.size.height);
        assert!(width > 0.0 && height > 0.0, "the track is laid out");
        window.drag(
            bounds.origin + gpui_kit::point(gpui_kit::px(width * 0.25), gpui_kit::px(height * 0.5)),
            bounds.origin + gpui_kit::point(gpui_kit::px(width * 0.75), gpui_kit::px(height * 0.5)),
            cx,
        );
        window.render_frame(cx);
        let value = content
            .read(cx)
            .text_layer_data_for_test()
            .expect("text data exists")
            .stroke
            .width;
        assert!(
            (value - 75.25).abs() <= 3.0,
            "dragging to 75% maps to the 1..100 track, got {value}"
        );

        window.click("opt-text-stroke-color", cx);
        window.render_frame(cx);
        assert!(
            window.find("color-picker").visible(),
            "the colour row opens the picker"
        );
        content.update(cx, |app, cx| {
            assert_eq!(
                app.state_for_test()
                    .read(cx)
                    .color_picker
                    .as_ref()
                    .map(|session| session.target),
                Some(crate::state::ColorTarget::TextStroke),
                "the picker edits the text stroke target"
            );
        });
        for digit in ["1", "2", "3", "4", "5", "6"] {
            window.press(digit, cx);
        }
        window.press("enter", cx);
        window.render_frame(cx);
        {
            let data = content
                .read(cx)
                .text_layer_data_for_test()
                .expect("text data exists");
            assert_eq!(data.stroke.color, "#123456");
            let state = content.read(cx).state_for_test().read(cx);
            assert_eq!(state.text_stroke_color, [0x12, 0x34, 0x56, 255]);
            assert_eq!(
                state.selected_text_stroke_color,
                Some([0x12, 0x34, 0x56, 255])
            );
        }

        window.click("opt-text-stroke-inside", cx);
        window.render_frame(cx);
        let data = content
            .read(cx)
            .text_layer_data_for_test()
            .expect("text data exists");
        assert_eq!(data.stroke.align, Some(TextStrokeAlign::Inside));
        assert_eq!(
            content.read(cx).state_for_test().read(cx).text_stroke_align,
            TextStrokeAlign::Inside
        );

        content.update(cx, |app, cx| {
            assert!(app.step_history(true, cx).expect("undo the position"));
        });
        window.render_frame(cx);
        let data = content
            .read(cx)
            .text_layer_data_for_test()
            .expect("text data exists");
        assert_eq!(
            data.stroke.align,
            Some(TextStrokeAlign::Outside),
            "undo restores the previous position"
        );

        window.press("escape", cx);
        assert!(
            !content
                .read(cx)
                .state_for_test()
                .read(cx)
                .text_stroke_popover_open,
            "Escape closes the popover"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn empty_text_rasterizes_to_a_transparent_one_by_one_bitmap(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            let doc_id = app.active_doc_id().unwrap();
            let id = app.next_unused_layer_id(&doc_id).unwrap();
            app.apply_core_command(
                &doc_id,
                photrez_core::protocol::Command::AddLayer {
                    id,
                    name: "Text".to_string(),
                    width: 1.0,
                    height: 1.0,
                    index: 0,
                    x: Some(0.5),
                    y: Some(0.5),
                    layer_type: Some(LayerType::Text),
                    shape_params: None,
                    text_data: Some(photrez_core::document::layer_params::TextData::default()),
                },
                true,
                cx,
            )
            .unwrap();
        });
        let layer_id = content
            .read(cx)
            .text_layer_id_for_test()
            .expect("the text layer exists");
        content.update(cx, |app, cx| {
            app.rasterize_selected_layer(cx)
                .expect("empty text rasterizes to a transparent bitmap");
        });
        let (width, height, rgba) = content
            .read(cx)
            .core_layer_pixels_for_test(&layer_id)
            .expect("the rasterized layer carries pixels");
        assert_eq!((width, height), (1, 1));
        assert_eq!(rgba, vec![0, 0, 0, 0]);
    })
    .expect("test window remains open");
}

/// The default text size is 5% of canvas height until the user overrides it.
#[gpui_kit::test]
fn text_size_default_tracks_the_canvas_until_the_user_overrides_it(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(1000, 800, cx).expect("document");
            app.select_canvas_tool(ToolId::Text, cx);
        });
        assert_eq!(
            content.read(cx).state_for_test().read(cx).text_font_size,
            40.0,
            "800px tall canvas defaults to 40px text"
        );
        content.update(cx, |app, cx| {
            app.create_document(1000, 4000, cx).expect("tall document");
            app.select_canvas_tool(ToolId::Text, cx);
        });
        assert_eq!(
            content.read(cx).state_for_test().read(cx).text_font_size,
            200.0,
            "the default is bounded at 240 and scales with the canvas"
        );
        content.update(cx, |app, cx| {
            app.set_text_font_size(64.0, cx).expect("explicit size");
        });
        content.update(cx, |app, cx| {
            app.create_document(1000, 800, cx).expect("document");
            app.select_canvas_tool(ToolId::Text, cx);
        });
        assert_eq!(
            content.read(cx).state_for_test().read(cx).text_font_size,
            64.0,
            "an explicit override survives canvas changes"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn lock_transparency_keeps_the_eraser_alpha(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let core_id = content
            .read(cx)
            .selected_layer_for_cursor(cx)
            .expect("selected layer")
            .1
            .id;
        content.update(cx, |app, cx| {
            app.toggle_layer_lock(core_id, photrez_core::protocol::LockKind::Transparency, cx);
        });
        let before = pixels(&content, cx).2;
        set_tool(&content, cx, ToolId::Eraser, 4.0);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        drag_doc(window, (w, h), (0.5, 0.5), (1.5, 0.5), cx);
        let after = pixels(&content, cx).2;
        assert!(
            after.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255),
            "the locked layer keeps every alpha"
        );
        assert_eq!(
            after, before,
            "eraser on lock_transparency is blocked instead of painting black"
        );
    })
    .expect("test window remains open");
}

/// A space typed into a rename is a character, not the raw key name.
#[gpui_kit::test]
fn a_rename_accepts_a_space(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let layer = content
            .read(cx)
            .selected_layer_for_cursor(cx)
            .expect("the fixture selects a layer")
            .1;
        content.update(cx, |app, cx| {
            app.begin_rename_layer(layer.id, window, cx);
            let event = gpui_kit::KeyDownEvent {
                keystroke: gpui_kit::Keystroke {
                    modifiers: Default::default(),
                    key: "space".to_string(),
                    key_char: None,
                },
                is_held: false,
                prefer_character_input: false,
            };
            assert!(app.rename_key(&event, cx), "the space is consumed");
        });
        let session = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .rename_layer
            .clone()
            .expect("the rename session is open");
        assert!(
            session.edit.ends_with(' '),
            "the space reaches the buffer: {:?}",
            session.edit.as_str()
        );
    })
    .expect("test window remains open");
}
