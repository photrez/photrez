//! Shape and Text tool interaction: live previews, direct manipulation,
//! thumbnails, Area creation, click re-editing, caret editing and one-step undo.

use super::*;

fn press(
    window: &mut gpui_kit::Window,
    doc: (u32, u32),
    at: (f32, f32),
    modifiers: gpui_kit::Modifiers,
    cx: &mut gpui_kit::App,
) {
    let (bounds, placement) = page(window, doc);
    dispatch_pointer_event(
        window,
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position: window_point(bounds, placement, doc, at.0, at.1),
            modifiers,
            ..Default::default()
        }),
        cx,
    );
}

fn drag_to(
    window: &mut gpui_kit::Window,
    doc: (u32, u32),
    at: (f32, f32),
    modifiers: gpui_kit::Modifiers,
    cx: &mut gpui_kit::App,
) {
    let (bounds, placement) = page(window, doc);
    dispatch_pointer_event(
        window,
        PlatformInput::MouseMove(MouseMoveEvent {
            position: window_point(bounds, placement, doc, at.0, at.1),
            pressed_button: Some(MouseButton::Left),
            modifiers,
        }),
        cx,
    );
}

fn release(window: &mut gpui_kit::Window, doc: (u32, u32), at: (f32, f32), cx: &mut gpui_kit::App) {
    let (bounds, placement) = page(window, doc);
    dispatch_pointer_event(
        window,
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position: window_point(bounds, placement, doc, at.0, at.1),
            ..Default::default()
        }),
        cx,
    );
}

fn assert_rect(actual: (f64, f64, f64, f64), expected: (f64, f64, f64, f64)) {
    let close = |a: f64, b: f64| (a - b).abs() < 0.6;
    assert!(
        close(actual.0, expected.0)
            && close(actual.1, expected.1)
            && close(actual.2, expected.2)
            && close(actual.3, expected.3),
        "expected {expected:?}, got {actual:?}"
    );
}

fn modifiers(shift: bool, alt: bool) -> gpui_kit::Modifiers {
    gpui_kit::Modifiers {
        shift,
        alt,
        ..Default::default()
    }
}

fn blank_document(content: &Entity<App>, cx: &mut gpui_kit::App) {
    content.update(cx, |app, cx| {
        app.create_document(200, 150, cx).expect("blank document");
    });
}

#[gpui_kit::test]
fn a_shape_drag_previews_live_with_shift_and_alt_before_committing(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        blank_document(&content, cx);
        set_tool(&content, cx, ToolId::Shape, 1.0);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        let layers_before = content.read(cx).active_core_layer_count_for_test().unwrap();
        press(window, (w, h), (10.0, 10.0), modifiers(false, false), cx);
        drag_to(window, (w, h), (60.0, 40.0), modifiers(false, false), cx);
        assert_rect(
            content
                .update(cx, |app, cx| app.shape_preview_for_test(cx))
                .expect("a shape drag previews before pointer-up"),
            (10.0, 10.0, 50.0, 30.0),
        );
        assert_eq!(
            content.read(cx).active_core_layer_count_for_test().unwrap(),
            layers_before,
            "the preview commits no layer"
        );

        // Pressing Shift without moving still squares the live preview.
        let _ = window.dispatch_event(
            PlatformInput::ModifiersChanged(gpui_kit::ModifiersChangedEvent {
                modifiers: modifiers(true, false),
                capslock: Default::default(),
            }),
            cx,
        );
        assert_rect(
            content
                .update(cx, |app, cx| app.shape_preview_for_test(cx))
                .unwrap(),
            (10.0, 10.0, 50.0, 50.0),
        );

        drag_to(window, (w, h), (60.0, 40.0), modifiers(false, true), cx);
        assert_rect(
            content
                .update(cx, |app, cx| app.shape_preview_for_test(cx))
                .unwrap(),
            (-40.0, -20.0, 100.0, 60.0),
        );

        release(window, (w, h), (60.0, 40.0), cx);
        window.render_frame(cx);
        let origins = content
            .read(cx)
            .core_layer_origins_for_test(LayerType::Shape);
        assert_eq!(origins.len(), 1);
        assert!(
            (origins[0].0 - 10.0).abs() < 0.6 && (origins[0].1 - 10.0).abs() < 0.6,
            "pointer-up commits the plain previewed rectangle: {origins:?}"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn shape_tool_handles_directly_transform_the_selected_shape(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        blank_document(&content, cx);
        set_tool(&content, cx, ToolId::Shape, 1.0);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        drag_doc(window, (w, h), (10.0, 10.0), (60.0, 40.0), cx);

        press(window, (w, h), (60.0, 40.0), modifiers(false, false), cx);
        assert!(
            content.read(cx).transform_drag_for_test().is_some(),
            "the south-east handle starts a transform drag inside the Shape tool"
        );
        release(window, (w, h), (80.0, 60.0), cx);
        window.render_frame(cx);
        let resized = content
            .read(cx)
            .selected_layer_for_cursor(cx)
            .expect("the shape stays selected")
            .1;
        assert!(
            resized.transform.scale_x > 1.0 && resized.transform.scale_y > 1.0,
            "the handle resize scaled the shape: {:?}",
            (resized.transform.scale_x, resized.transform.scale_y)
        );

        let (frame_w, frame_h) = crate::app::transform_geometry::layer_frame_size(&resized);
        let center = (
            resized.transform.x + frame_w * resized.transform.scale_x / 2.0,
            resized.transform.y + frame_h * resized.transform.scale_y / 2.0,
        );
        for held in [modifiers(true, false), modifiers(false, true)] {
            press(window, (w, h), (center.0 as f32, center.1 as f32), held, cx);
            assert!(
                content.read(cx).transform_drag_for_test().is_some(),
                "Shift/Alt on the selected frame transforms instead of drawing a new shape"
            );
            release(window, (w, h), (center.0 as f32, center.1 as f32), cx);
        }
        press(
            window,
            (w, h),
            (center.0 as f32, center.1 as f32),
            modifiers(false, false),
            cx,
        );
        assert!(
            content.read(cx).transform_drag_for_test().is_some(),
            "a press inside the frame moves the shape"
        );
        release(window, (w, h), (center.0 as f32, center.1 as f32), cx);

        // A handle past the page edge still transforms under Shift.
        content.update(cx, |app, cx| {
            app.set_transform_field("num-w", 195.0, cx)
                .expect("grow past the page");
        });
        window.render_frame(cx);
        let grown = content
            .read(cx)
            .selected_layer_for_cursor(cx)
            .expect("the shape stays selected")
            .1;
        let (frame_w, frame_h) = crate::app::transform_geometry::layer_frame_size(&grown);
        let se = (
            (grown.transform.x + frame_w * grown.transform.scale_x) as f32,
            (grown.transform.y + frame_h * grown.transform.scale_y) as f32,
        );
        assert!(se.0 > 200.0, "the handle lies outside the page: {se:?}");
        press(window, (w, h), se, modifiers(true, false), cx);
        {
            let app = content.read(cx);
            assert!(
                app.transform_drag_for_test().is_some(),
                "an outside-page handle transforms with Shift: se={se:?} transform={:?} pending={}",
                app.selected_transform_for_test(cx),
                app.pending_gesture.is_some()
            );
        }
        release(window, (w, h), se, cx);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn a_shape_row_thumbnail_is_rasterized_with_a_transparent_background(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(100, 100, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Shape, 1.0);
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.shape_kind = photrez_core::document::layer_params::ShapeKind::Ellipse;
            });
        });
        window.render_frame(cx);
        drag_doc(window, (100, 100), (10.0, 10.0), (90.0, 90.0), cx);
        let bytes = content
            .read(cx)
            .layer_thumb_bytes_for_test(0)
            .expect("the shape row has a rasterized thumbnail");
        let alphas: Vec<u8> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| pixel[3])
            .collect();
        assert!(
            alphas.contains(&0),
            "the thumbnail keeps its transparent background"
        );
        assert!(
            alphas.iter().any(|alpha| *alpha > 0),
            "the thumbnail paints the shape"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn a_text_drag_previews_and_creates_an_area_box(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        blank_document(&content, cx);
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        let layers_before = content.read(cx).active_core_layer_count_for_test().unwrap();
        press(window, (w, h), (20.0, 20.0), modifiers(false, false), cx);
        drag_to(window, (w, h), (80.0, 50.0), modifiers(false, false), cx);
        assert_rect(
            content
                .update(cx, |app, cx| app.text_box_preview_for_test(cx))
                .expect("an area drag previews its box"),
            (20.0, 20.0, 60.0, 30.0),
        );
        assert_eq!(
            content.read(cx).active_core_layer_count_for_test().unwrap(),
            layers_before
        );
        release(window, (w, h), (80.0, 50.0), cx);
        window.render_frame(cx);

        let session = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .text_edit
            .clone()
            .expect("the area layer opens its editor");
        assert_eq!(
            session.data.box_mode,
            photrez_core::document::layer_params::TextBoxMode::Area
        );
        assert!((session.data.box_width - 60.0).abs() < 0.6, "{session:?}");
        assert!((session.data.box_height - 30.0).abs() < 0.6, "{session:?}");
        assert!((session.doc_x - 20.0).abs() < 0.6 && (session.doc_y - 20.0).abs() < 0.6);
    })
    .expect("test window remains open");
}

/// Type `text`, commit, and reopen it by clicking the layer with the Text tool.
fn open_committed_text(
    window: &mut gpui_kit::Window,
    content: &Entity<App>,
    cx: &mut gpui_kit::App,
    text: &str,
) -> String {
    set_tool(content, cx, ToolId::Text, 1.0);
    window.render_frame(cx);
    let (w, h, _) = pixels(content, cx);
    drag_doc(window, (w, h), (50.0, 50.0), (50.0, 50.0), cx);
    tab_to_canvas(window, cx);
    for character in text.chars() {
        window.press(&character.to_string(), cx);
    }
    content.update(cx, |app, cx| {
        app.commit_text_edit(cx).expect("the text commits");
    });
    window.render_frame(cx);
    let layer_id = content
        .read(cx)
        .text_layer_id_for_test()
        .expect("the committed text layer exists");
    drag_doc(window, (w, h), (52.0, 52.0), (52.0, 52.0), cx);
    assert_eq!(
        content.read(cx).text_edit_content_for_test(cx).as_deref(),
        Some(text),
        "a Text-tool click reopens the existing layer instead of stacking a new one"
    );
    layer_id
}

#[gpui_kit::test]
fn clicking_an_existing_text_layer_re_edits_it(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        blank_document(&content, cx);
        let layer_id = open_committed_text(window, &content, cx, "hi");
        let layers = content
            .read(cx)
            .active_core_layer_types_for_test()
            .expect("layers exist")
            .iter()
            .filter(|kind| matches!(kind, LayerType::Text))
            .count();
        assert_eq!(layers, 1, "the click re-uses the layer ({layer_id})");
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn text_editing_navigates_selects_deletes_and_pastes(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        blank_document(&content, cx);
        open_committed_text(window, &content, cx, "ab");
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("XY".to_string()));

        window.press("left", cx);
        assert_eq!(
            content.read(cx).text_edit_caret_for_test(cx),
            Some((1, None)),
            "Left moves the caret without splitting the string"
        );
        window.press("x", cx);
        assert_eq!(
            content.read(cx).text_edit_content_for_test(cx).as_deref(),
            Some("axb"),
            "typing inserts at the caret, not the end"
        );
        window.press("delete", cx);
        assert_eq!(
            content.read(cx).text_edit_content_for_test(cx).as_deref(),
            Some("ax"),
            "Delete removes the character after the caret"
        );
        window.press("home", cx);
        window.press("ctrl-v", cx);
        assert_eq!(
            content.read(cx).text_edit_content_for_test(cx).as_deref(),
            Some("XYax"),
            "Home then paste inserts at the line start"
        );
        window.press("ctrl-a", cx);
        assert_eq!(
            content.read(cx).text_edit_caret_for_test(cx),
            Some((4, Some(0))),
            "Ctrl+A selects the whole buffer"
        );
        window.press("z", cx);
        assert_eq!(
            content.read(cx).text_edit_content_for_test(cx).as_deref(),
            Some("z"),
            "typing replaces the selection"
        );
        window.press("home", cx);
        window.press("ctrl-delete", cx);
        assert_eq!(
            content.read(cx).text_edit_content_for_test(cx).as_deref(),
            Some(""),
            "Ctrl+Delete still reaches the text editor instead of the fill shortcut"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn committing_text_and_its_name_is_one_undo_step(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        blank_document(&content, cx);
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        drag_doc(window, (w, h), (40.0, 40.0), (40.0, 40.0), cx);
        tab_to_canvas(window, cx);
        window.press("h", cx);
        window.press("i", cx);
        let cursor_before = content
            .read(cx)
            .active_core_history_cursor_for_test()
            .expect("the fixture has history");
        content.update(cx, |app, cx| {
            app.commit_text_edit(cx).expect("the text commits");
        });
        let cursor_after = content
            .read(cx)
            .active_core_history_cursor_for_test()
            .expect("the fixture has history");
        assert_eq!(
            cursor_after,
            cursor_before + 1,
            "content and default name share one history entry"
        );
        let layer_id = content
            .read(cx)
            .text_layer_id_for_test()
            .expect("the text layer exists");
        assert_eq!(
            content
                .read(cx)
                .active_core_layer_names_for_test()
                .expect("layers exist")
                .first()
                .map(String::as_str),
            Some("hi"),
            "the default layer name follows the first line"
        );

        content.update(cx, |app, cx| {
            app.undo_document_action(&crate::app::history::UndoDocument, cx);
        });
        assert_eq!(
            content.read(cx).text_layer_content_for_test(&layer_id),
            Some(String::new()),
            "one undo reverts the committed text"
        );
        assert!(
            content
                .read(cx)
                .active_core_layer_names_for_test()
                .expect("layers exist")
                .first()
                .is_some_and(|name| name.starts_with("Text at")),
            "one undo reverts the default name too"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn the_box_mode_control_projects_and_refreshes_the_live_box(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    // Wide enough that the text bar keeps the box-mode trigger inline.
    let (window, content, _source) = mount_fixture_app_sized(cx, &directory, 1600.0);
    cx.update_window(window.into(), |_, window, cx| {
        blank_document(&content, cx);
        open_committed_text(window, &content, cx, "a");
        window.click("opt-box-mode", cx);
        window.render_frame(cx);
        window.click("opt-box-mode-area", cx);
        window.render_frame(cx);
        let session = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .text_edit
            .clone()
            .expect("the session stays open");
        assert_eq!(
            session.data.box_mode,
            photrez_core::document::layer_params::TextBoxMode::Area
        );
        assert_eq!(
            session.preview.0, 200,
            "the preview refreshed to the seeded area box"
        );
        assert!(
            session.preview.1 > 1,
            "the seeded area box has a real height"
        );
        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .selected_text_box_mode,
            photrez_core::document::layer_params::TextBoxMode::Area
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn typography_controls_are_wired_and_font_selects(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        blank_document(&content, cx);
        open_committed_text(window, &content, cx, "a");
        content.update(cx, |app, cx| {
            app.commit_text_edit(cx).expect("the text commits");
        });
        window.render_frame(cx);
        assert!(
            window.try_find("properties-typography").is_some(),
            "the typography section mounts for a text layer"
        );
        assert!(
            window.try_find("properties-text-badge").is_some(),
            "the properties card paints the text badge"
        );

        let field_id = |content: &Entity<App>, cx: &mut gpui_kit::App| {
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .num_field
                .as_ref()
                .map(|field| field.id)
        };
        for (control, expected) in [
            ("prop-text-size", "prop-text-size"),
            ("prop-text-line-height", "prop-text-line-height"),
            ("prop-text-letter-spacing", "prop-text-letter-spacing"),
        ] {
            window.click(control, cx);
            assert_eq!(field_id(&content, cx), Some(expected));
            window.press("escape", cx);
        }

        window.click("prop-text-weight", cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).open_select,
            Some("prop-text-weight")
        );
        window.click("prop-text-weight-option-5", cx);
        window.render_frame(cx);
        assert_eq!(
            content
                .read(cx)
                .text_layer_data_for_test()
                .map(|data| data.font_weight),
            Some(700.0),
            "the weight select edits the layer"
        );

        window.click("prop-text-box-mode", cx);
        window.click("prop-text-box-mode-option-1", cx);
        window.render_frame(cx);
        assert_eq!(
            content
                .read(cx)
                .text_layer_data_for_test()
                .map(|data| data.box_mode),
            Some(photrez_core::document::layer_params::TextBoxMode::Area),
            "the box-mode select edits the layer"
        );

        window.click("prop-text-font", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).open_select,
            Some("prop-text-font"),
            "the font row opens the family picker"
        );
        let family = crate::app::text::font_families()
            .first()
            .cloned()
            .expect("the font database lists a family");
        window.click("font-picker-row-0", cx);
        window.render_frame(cx);
        assert_eq!(
            content
                .read(cx)
                .text_layer_data_for_test()
                .map(|data| data.font_family),
            Some(family),
            "the family picker edits the layer"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn text_chords_copy_cut_and_never_insert(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        blank_document(&content, cx);
        open_committed_text(window, &content, cx, "ab");
        window.press("ctrl-a", cx);
        window.press("ctrl-c", cx);
        assert_eq!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some("ab"),
            "Ctrl+C copies the selection"
        );
        window.press("ctrl-x", cx);
        assert_eq!(
            content.read(cx).text_edit_content_for_test(cx).as_deref(),
            Some(""),
            "Ctrl+X removes the selection"
        );
        assert_eq!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some("ab"),
            "Ctrl+X also copies"
        );
        window.press("ctrl-v", cx);
        assert_eq!(
            content.read(cx).text_edit_content_for_test(cx).as_deref(),
            Some("ab")
        );
        window.press("ctrl-b", cx);
        window.press("alt-q", cx);
        assert_eq!(
            content.read(cx).text_edit_content_for_test(cx).as_deref(),
            Some("ab"),
            "a chord or an Alt key never inserts its letter"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn text_transform_fields_read_and_scale_the_ink_frame(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        blank_document(&content, cx);
        open_committed_text(window, &content, cx, "W");
        let layer = content
            .read(cx)
            .selected_layer_for_cursor(cx)
            .expect("the text layer is selected")
            .1;
        let (ink_w, ink_h) = crate::app::transform_geometry::layer_frame_size(&layer);
        let readout = content
            .read(cx)
            .transform_readout(cx)
            .expect("the text layer has a readout");
        assert_eq!(readout.width, ink_w * layer.transform.scale_x);
        assert_eq!(readout.height, ink_h * layer.transform.scale_y);
        assert!(
            readout.width < 200.0,
            "the frame is the ink, not the canvas"
        );

        content.update(cx, |app, cx| {
            app.set_transform_field("prop-w", ink_w * 2.0, cx)
                .expect("width edit applies");
        });
        let scaled = content
            .read(cx)
            .selected_layer_for_cursor(cx)
            .expect("the text layer stays selected")
            .1;
        assert!(
            (scaled.transform.scale_x - 2.0).abs() < 1e-6,
            "a width edit scales against the ink frame: {}",
            scaled.transform.scale_x
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn a_text_style_edit_reaches_the_live_session(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        blank_document(&content, cx);
        open_committed_text(window, &content, cx, "a");
        content.update(cx, |app, cx| {
            app.set_text_font_weight(700.0, cx)
                .expect("the weight edit applies");
        });
        let session = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .text_edit
            .clone()
            .expect("the session is open");
        assert_eq!(
            session.data.font_weight, 700.0,
            "the live session takes the same style mutation"
        );
        assert_eq!(
            content
                .read(cx)
                .text_layer_data_for_test()
                .map(|data| data.font_weight),
            Some(700.0),
            "the layer keeps it too"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn the_shape_preview_texture_is_reused_and_retired(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        blank_document(&content, cx);
        set_tool(&content, cx, ToolId::Shape, 1.0);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        let retired_before = content.read(cx).retired_texture_count_for_test();
        press(window, (w, h), (10.0, 10.0), modifiers(false, false), cx);
        drag_to(window, (w, h), (60.0, 40.0), modifiers(false, false), cx);
        let first = content
            .update(cx, |app, cx| app.shape_preview_image_ptr_for_test(cx))
            .expect("the drag has a preview image");
        drag_to(window, (w, h), (60.0, 40.0), modifiers(false, false), cx);
        let second = content
            .update(cx, |app, cx| app.shape_preview_image_ptr_for_test(cx))
            .expect("the drag keeps its preview image");
        assert_eq!(first, second, "an unchanged preview reuses its texture");
        drag_to(window, (w, h), (70.0, 50.0), modifiers(false, false), cx);
        let third = content
            .update(cx, |app, cx| app.shape_preview_image_ptr_for_test(cx))
            .expect("the changed drag has a preview image");
        assert_ne!(first, third, "a changed rect rebuilds the image");
        assert!(
            content.read(cx).retired_texture_count_for_test() > retired_before,
            "the replaced image is retired"
        );
        release(window, (w, h), (70.0, 50.0), cx);
        assert!(
            content
                .update(cx, |app, cx| app.shape_preview_image_ptr_for_test(cx))
                .is_none(),
            "pointer-up clears the cached preview"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn a_locked_text_layer_is_not_an_edit_target(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        blank_document(&content, cx);
        open_committed_text(window, &content, cx, "a");
        content.update(cx, |app, cx| {
            app.commit_text_edit(cx).expect("the text commits");
        });
        let layer_id = content
            .read(cx)
            .text_layer_id_for_test()
            .expect("the text layer exists");
        assert!(
            content.read(cx).text_layer_for_edit(&layer_id).is_some(),
            "an unlocked text layer is editable"
        );
        content.update(cx, |app, cx| app.toggle_layer_locked(layer_id.clone(), cx));
        assert!(
            content.read(cx).text_layer_for_edit(&layer_id).is_none(),
            "a locked text layer keeps rename, not text edit"
        );
        content.update(cx, |app, cx| app.toggle_layer_locked(layer_id.clone(), cx));
        assert!(
            content.read(cx).text_layer_for_edit(&layer_id).is_some(),
            "unlocking restores the edit target"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn the_shape_preview_paints_at_the_rasterized_size(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        blank_document(&content, cx);
        set_tool(&content, cx, ToolId::Shape, 1.0);
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.shape_stroke = true;
                state.shape_stroke_width = 4.0;
            });
        });
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        press(window, (w, h), (10.0, 10.0), modifiers(false, false), cx);
        drag_to(window, (w, h), (60.0, 40.0), modifiers(false, false), cx);
        let gesture = content
            .update(cx, |app, cx| app.shape_preview_for_test(cx))
            .expect("the drag previews");
        let painted = content
            .update(cx, |app, cx| app.shape_preview_paint_rect_for_test(cx))
            .expect("the preview paints");
        assert!(
            painted.2 > gesture.2 + 2.0 && painted.3 > gesture.3 + 2.0,
            "the painted image keeps the stroke padding: gesture {gesture:?}, painted {painted:?}"
        );
        release(window, (w, h), (60.0, 40.0), cx);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn the_stroke_picker_seeds_the_selected_shape_colour(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        blank_document(&content, cx);
        set_tool(&content, cx, ToolId::Shape, 1.0);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        drag_doc(window, (w, h), (10.0, 10.0), (60.0, 40.0), cx);
        content.update(cx, |app, cx| {
            // The tool default must not win over the selected shape's outline.
            app.state_for_test().update(cx, |state, _| {
                state.shape_stroke_color = [0, 0, 0, 255];
            });
        });
        let (seed, expected) = content.update(cx, |app, cx| {
            let expected = app
                .state_for_test()
                .read(cx)
                .selected_shape
                .as_ref()
                .and_then(|params| crate::palette::parse_hex(&params.stroke.color))
                .expect("the shape has an outline colour");
            (
                app.current_color(crate::state::ColorTarget::ShapeStroke, cx),
                expected,
            )
        });
        assert_eq!(seed, expected, "the picker starts from the shape outline");
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn menu_navigation_wins_over_live_text_editing(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        blank_document(&content, cx);
        open_committed_text(window, &content, cx, "a");
        window.click("opt-more", cx);
        window.render_frame(cx);
        window.click("opt-box-mode", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).open_select,
            Some("opt-box-mode"),
            "the box-mode menu opens over the live session"
        );
        window.press("down", cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).select_cursor,
            1,
            "Down moves the menu cursor"
        );
        window.press("enter", cx);
        window.render_frame(cx);
        let session = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .text_edit
            .clone()
            .expect("the session stays open");
        assert_eq!(
            session.data.box_mode,
            photrez_core::document::layer_params::TextBoxMode::Area,
            "Down/Enter navigate the open menu instead of editing text"
        );
        assert_eq!(
            session.content, "a",
            "Enter chose the menu row instead of inserting a newline"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn a_rejected_text_draft_blocks_document_activation(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        blank_document(&content, cx);
        let first = content
            .read(cx)
            .active_document_id_for_test()
            .expect("the first document");
        content.update(cx, |app, cx| {
            app.create_document(100, 100, cx).expect("second document");
        });
        let second = content
            .read(cx)
            .active_document_id_for_test()
            .expect("the second document");
        content.update(cx, |app, cx| {
            app.activate_document(&first, cx)
                .expect("back to the first");
        });
        open_committed_text(window, &content, cx, "a");
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                if let Some(session) = state.text_edit.as_mut() {
                    session.data.font_size = 9000.0;
                    session.content = "x".to_string();
                }
            });
        });
        let result = content.update(cx, |app, cx| app.activate_document(&second, cx));
        assert!(result.is_err(), "a refused commit stops activation");
        assert_eq!(
            content.read(cx).active_document_id_for_test(),
            Some(first),
            "the editor stays on the document that owns the draft"
        );
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .text_edit
                .is_some(),
            "the rejected draft survives"
        );
    })
    .expect("test window remains open");
}

/// A locked text layer keeps every typography trigger inert.
#[gpui_kit::test]
fn locked_text_layer_keeps_typography_triggers_inert(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        blank_document(&content, cx);
        open_committed_text(window, &content, cx, "a");
        content.update(cx, |app, cx| {
            app.commit_text_edit(cx).expect("the text commits");
        });
        let core_id = content
            .read(cx)
            .selected_layer_for_cursor(cx)
            .expect("the text layer is selected")
            .1
            .id;
        content.update(cx, |app, cx| app.toggle_layer_locked(core_id, cx));
        window.render_frame(cx);
        let before = {
            let state = content.read(cx).state_for_test();
            let state = state.read(cx);
            (state.selected_text_italic, state.selected_text_underline)
        };

        window.click("prop-text-italic", cx);
        window.render_frame(cx);
        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .selected_text_italic,
            before.0,
            "a locked layer ignores the italic toggle"
        );
        window.click("prop-text-underline", cx);
        window.render_frame(cx);
        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .selected_text_underline,
            before.1,
            "a locked layer ignores the underline toggle"
        );
        for id in ["prop-text-font", "prop-text-weight", "prop-text-box-mode"] {
            window.click(id, cx);
            window.render_frame(cx);
            assert_eq!(
                content.read(cx).state_for_test().read(cx).open_select,
                None,
                "{id} opens no popover while locked"
            );
        }
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn shape_tool_handles_direction_shift_alt_margin_click_guard_and_select(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        blank_document(&content, cx);
        set_tool(&content, cx, ToolId::Shape, 1.0);
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.shape_kind = photrez_core::document::layer_params::ShapeKind::Line;
                state.shape_arrow_head = true;
                state.shape_stroke = true;
                state.shape_stroke_width = 4.0;
                state.shape_fill = false;
            });
        });
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        let initial_layers = content.read(cx).active_core_layer_count_for_test().unwrap();

        // Click without drag (<3px) must not create a 1x1 shape layer.
        press(window, (w, h), (40.0, 40.0), modifiers(false, false), cx);
        release(window, (w, h), (40.0, 40.0), cx);
        assert_eq!(
            content.read(cx).active_core_layer_count_for_test().unwrap(),
            initial_layers,
            "accidental click (<3px) must not create a shape layer"
        );

        // Right-to-left drag on Line+Arrow sets flip_h=true and offsets by -margin.
        press(window, (w, h), (80.0, 50.0), modifiers(false, false), cx);
        drag_to(window, (w, h), (20.0, 50.0), modifiers(true, false), cx);
        release(window, (w, h), (20.0, 50.0), cx);
        assert_eq!(
            content.read(cx).active_core_layer_count_for_test().unwrap(),
            initial_layers + 1
        );
        let (flip_h, params, layer_w, layer_h, tx) = content.update(cx, |app, cx| {
            let (_, layer) = app.selected_layer(cx).expect("selected shape");
            (
                layer.transform.flip_h,
                layer.shape_params.clone().expect("shape params"),
                layer.width,
                layer.height,
                layer.transform.x,
            )
        });
        assert!(flip_h, "right-to-left line drag must set flip_h");
        assert!(
            params.height < 1.0,
            "horizontal Shift-snapped line must stay flat, got h={}",
            params.height
        );
        let (expected_w, expected_h) =
            photrez_core::render::shape_raster_dimensions(&params).expect("shape dims");
        assert_eq!(
            (layer_w, layer_h),
            (f64::from(expected_w), f64::from(expected_h)),
            "shape layer width/height must match rasterized bitmap, not doc size"
        );
        assert!(
            tx < 20.0,
            "stroked arrow transform.x ({tx}) must be offset by -margin"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn shape_option_bar_has_arrow_preset_and_block_arrow_label(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        blank_document(&content, cx);
        set_tool(&content, cx, ToolId::Shape, 1.0);
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            // Index 3 is the dedicated Arrow preset (Line + arrow_head = true).
            app.choose_select("opt-shape-kind", 3, cx);
        });
        let state = content.read(cx).state_for_test().read(cx);
        assert_eq!(
            state.shape_kind,
            photrez_core::document::layer_params::ShapeKind::Line
        );
        assert!(
            state.shape_arrow_head,
            "Arrow preset must enable arrow_head on Line"
        );
    })
    .expect("test window remains open");
}
