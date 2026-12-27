//! Text sessions and the mounted persistence of shape and text layers, including what
//! reaches an exported PNG.

use super::*;

#[gpui_kit::test]
fn text_click_opens_an_editor_and_typing_commits_to_the_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        drag_doc(window, (w, h), (0.5, 0.5), (0.5, 0.5), cx);
        assert_eq!(
            content.read(cx).text_edit_content_for_test(cx).as_deref(),
            Some(""),
            "the text click opens an empty editor"
        );
        assert!(
            window.try_find("text-editor").is_some(),
            "the in-place editor overlay is mounted"
        );
        assert!(
            window.try_find("text-editor-hint").is_some(),
            "the overlay shows the key legend"
        );

        tab_to_canvas(window, cx);
        window.press("h", cx);
        window.press("i", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).text_edit_content_for_test(cx).as_deref(),
            Some("hi")
        );
        window.press("ctrl-enter", cx);
        window.render_frame(cx);
        assert!(
            content.read(cx).text_edit_content_for_test(cx).is_none(),
            "Ctrl+Enter closes the editor"
        );
        let text_id = content
            .read(cx)
            .text_layer_id_for_test()
            .expect("the text layer exists");
        assert_eq!(
            content
                .read(cx)
                .text_layer_content_for_test(&text_id)
                .as_deref(),
            Some("hi"),
            "the typed text is committed to the layer"
        );
        assert!(
            content
                .read(cx)
                .active_document_save_state_for_test()
                .is_some_and(|(_, _, dirty)| dirty)
        );
    })
    .expect("test window remains open");
}

/// The edit box tracks the session's rasterized preview, so a change to its
/// chrome cannot quietly resize it.
///
/// Bounds only: a mounted test reads geometry, never colour, so the ring's two
/// paints are not observed by this test.
#[gpui_kit::test]
fn text_edit_box_bounds_track_the_session_preview(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        let (doc_w, doc_h, _) = pixels(&content, cx);
        drag_doc(window, (doc_w, doc_h), (0.5, 0.5), (0.5, 0.5), cx);
        tab_to_canvas(window, cx);
        window.press("h", cx);
        window.press("i", cx);
        window.render_frame(cx);

        let session = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .text_edit
            .clone()
            .expect("the text session is open");
        let (canvas_bounds, placement) = page(window, (doc_w, doc_h));
        let zoom = placement.2 / doc_w as f32;
        let font_size = session.data.font_size as f32 * zoom;
        let box_bounds = window.find("text-editor-box").bounds();
        assert_eq!(
            f32::from(box_bounds.size.width),
            (session.preview.0 as f32 * zoom).max(24.0),
            "the box width follows the preview width, not its own chrome"
        );
        assert_eq!(
            f32::from(box_bounds.size.height),
            (session.preview.1 as f32 * zoom).max(font_size + 12.0),
            "the box height follows the preview height"
        );
        assert_eq!(
            box_bounds.origin,
            canvas_bounds.origin
                + gpui_kit::point(
                    gpui_kit::px(placement.0 + session.doc_x as f32 * zoom),
                    gpui_kit::px(placement.1 + session.doc_y as f32 * zoom),
                ),
            "the box stays anchored to the layer's document origin"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn text_escape_cancels_the_session_and_removes_the_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        let before = content.read(cx).active_core_layer_count_for_test().unwrap();
        drag_doc(window, (w, h), (0.5, 0.5), (0.5, 0.5), cx);
        tab_to_canvas(window, cx);
        window.press("x", cx);
        window.press("escape", cx);
        window.render_frame(cx);
        assert!(
            content.read(cx).text_edit_content_for_test(cx).is_none(),
            "Escape closes the editor"
        );
        assert_eq!(
            content.read(cx).active_core_layer_count_for_test().unwrap(),
            before,
            "Escape removes the temporary text layer"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn mounted_shape_saves_and_reloads_as_a_shape_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Shape, 1.0);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        drag_doc(window, (w, h), (0.1, 0.1), (0.9, 0.9), cx);
        let saved = directory.path().join("shape-saved.ptz");
        content
            .update(cx, |app, cx| app.save_to_path_for_test(&saved, cx))
            .expect("shape document saves");
        let file_io = LocalFileIo::new(directory.path(), directory.path().join("approvals.json"))
            .expect("file boundary");
        file_io.approve_path(&saved).expect("saved path approved");
        content
            .update(cx, |app, cx| {
                app.open_startup_document_for_test(&saved, &file_io, cx)
            })
            .expect("saved document reopens");
        let types = content
            .read(cx)
            .active_core_layer_types_for_test()
            .expect("layers exist");
        assert!(
            types
                .iter()
                .any(|kind| matches!(kind, photrez_core::document::content::LayerType::Shape)),
            "the shape layer survives save/reload: {types:?}"
        );
        let _ = source;
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn mounted_text_renders_into_the_exported_png(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(160, 96, cx).expect("blank document");
            app.state_for_test().update(cx, |state, _| {
                state.active_tool = ToolId::Text;
                state.fg_color = [0, 0, 0, 255];
            });
        });
        window.render_frame(cx);
        drag_doc(window, (160, 96), (12.0, 12.0), (12.0, 12.0), cx);
        tab_to_canvas(window, cx);
        window.press("a", cx);
        window.press("g", cx);
        window.press("ctrl-enter", cx);
        window.render_frame(cx);

        let exported = directory.path().join("text-export.png");
        content
            .update(cx, |app, cx| app.export_to_path_for_test(&exported, cx))
            .expect("text document exports");
        let image = ::image::open(&exported)
            .expect("exported PNG opens")
            .to_rgba8();
        let ink = image
            .pixels()
            .filter(|pixel| pixel[0] < 100 && pixel[1] < 100 && pixel[2] < 100)
            .count();
        assert!(ink > 0, "the exported PNG contains text ink");
    })
    .expect("test window remains open");
}

/// Save, Export and Print commit a live text draft before reading the document.
#[gpui_kit::test]
fn save_export_and_print_commit_a_live_text_draft(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        let layer_id = open_existing_text_session(window, &content, cx);
        for (index, action) in ["save", "export", "print"].into_iter().enumerate() {
            let draft = format!("draft-{action}");
            content.update(cx, |app, cx| {
                app.state_for_test().update(cx, |state, _| {
                    state
                        .text_edit
                        .as_mut()
                        .expect("the text session is open")
                        .content = draft.clone();
                });
                match action {
                    "save" => app.save_document_action(&crate::app::SaveDocument, cx),
                    "export" => app.export_document_action(&crate::app::ExportDocument, cx),
                    _ => app.print_document_action(&crate::app::PrintDocument, cx),
                }
            });
            assert!(
                content.read(cx).text_edit_content_for_test(cx).is_none(),
                "{action} commits the live text draft"
            );
            let layer = content
                .read(cx)
                .selected_layer_for_cursor(cx)
                .expect("the text layer stays selected")
                .1;
            assert_eq!(
                layer.text_data.expect("the layer is text").content,
                draft,
                "{action} keeps the typed text"
            );
            content.update(cx, |app, cx| app.close_active_dialog(cx));
            if index < 2 {
                let data = content
                    .read(cx)
                    .text_layer_data_for_test()
                    .expect("the layer is text");
                content.update(cx, |app, cx| {
                    app.begin_text_edit_existing(layer_id.clone(), 0.0, 0.0, data, cx);
                });
            }
        }
    })
    .expect("test window remains open");
}

/// Two Text rows must not share stateful element ids.
#[gpui_kit::test]
fn two_text_rows_render_with_distinct_row_ids(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_archive_app(
        cx,
        &directory,
        super::super::commands::multi_layer_archive_with(false),
    );
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                for flags in state.layer_flags.iter_mut().take(2) {
                    flags.is_text = true;
                }
            });
        });
        window.render_frame(cx);
        let rows: Vec<u64> = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .layers
            .iter()
            .take(2)
            .map(|row| row.id)
            .collect();
        assert_eq!(rows.len(), 2);
        for row in rows {
            assert!(
                window.try_find(format!("layer-text-thumb-{row}")).is_some(),
                "row {row} mounts its own thumbnail id"
            );
            assert!(
                window.try_find(format!("layer-text-badge-{row}")).is_some(),
                "row {row} mounts its own badge id"
            );
        }
    })
    .expect("test window remains open");
}

/// Commit one text layer and open an edit session on it. Returns its id.
fn open_existing_text_session(
    window: &mut gpui_kit::Window,
    content: &Entity<App>,
    cx: &mut gpui_kit::App,
) -> String {
    set_tool(content, cx, ToolId::Text, 1.0);
    window.render_frame(cx);
    let (w, h, _) = pixels(content, cx);
    drag_doc(window, (w, h), (0.5, 0.5), (0.5, 0.5), cx);
    tab_to_canvas(window, cx);
    window.press("a", cx);
    content.update(cx, |app, cx| {
        let _ = app.commit_text_edit(cx);
    });
    window.render_frame(cx);
    let layer_id = content
        .read(cx)
        .text_layer_id_for_test()
        .expect("the committed text layer exists");
    let data = content
        .read(cx)
        .text_layer_data_for_test()
        .expect("the layer is text");
    content.update(cx, |app, cx| {
        app.begin_text_edit_existing(layer_id.clone(), 0.0, 0.0, data, cx);
    });
    tab_to_canvas(window, cx);
    layer_id
}

fn click_doc_at(
    window: &mut gpui_kit::Window,
    doc: (u32, u32),
    at: (f32, f32),
    cx: &mut gpui_kit::App,
) {
    let (_, placement) = page(window, doc);
    let local = gpui_kit::point(
        gpui_kit::px(placement.0 + at.0 / doc.0 as f32 * placement.2),
        gpui_kit::px(placement.1 + at.1 / doc.1 as f32 * placement.3),
    );
    window.click_at("canvas-hitbox", local, cx);
    window.render_frame(cx);
}

fn double_click_doc(
    window: &mut gpui_kit::Window,
    doc: (u32, u32),
    at: (f32, f32),
    cx: &mut gpui_kit::App,
) {
    let (bounds, placement) = page(window, doc);
    let position = window_point(bounds, placement, doc, at.0, at.1);
    for click_count in [1usize, 2] {
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position,
                click_count,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position,
                click_count,
                modifiers: Default::default(),
            }),
            cx,
        );
    }
    window.render_frame(cx);
}

#[gpui_kit::test]
fn double_clicking_a_text_layer_opens_its_editor(cx: &mut gpui_kit::TestAppContext) {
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
        let layer = content
            .read(cx)
            .selected_layer_for_cursor(cx)
            .expect("the text layer is selected")
            .1;
        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);
        double_click_doc(
            window,
            (w, h),
            (layer.transform.x as f32, layer.transform.y as f32),
            cx,
        );
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_tool,
            ToolId::Text,
            "double-click switches to the Text tool"
        );
        assert_eq!(
            content.read(cx).text_edit_content_for_test(cx).as_deref(),
            Some("a"),
            "double-click opens the layer's editor"
        );
    })
    .expect("test window remains open");
}

/// A text edit starts from the layer row, not a rename: a double-click on a
/// text layer's name in the Layers panel opens its editor.
#[gpui_kit::test]
fn double_clicking_a_text_layer_row_opens_its_editor(cx: &mut gpui_kit::TestAppContext) {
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
        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .layer_flags
                .iter()
                .any(|flags| flags.is_text),
            "the projection marks the text layer so its row shows the T badge"
        );

        let row_id = content.read(cx).state_for_test().read(cx).selected_layer;
        assert!(
            window.find(format!("layer-text-badge-{row_id}")).visible(),
            "the text layer's row paints the accent T badge"
        );

        window.double_click(format!("layer-name-{row_id}"), cx);
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .rename_layer
                .is_some(),
            "the name double-click opens the inline rename"
        );
        window.press("escape", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_tool,
            ToolId::Move,
            "renaming from the row leaves the tool alone"
        );
        content.update(cx, |app, cx| {
            let _ = app.commit_text_edit(cx);
        });
        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);

        window.double_click(format!("layer-text-thumb-{row_id}"), cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).text_edit_content_for_test(cx).as_deref(),
            Some("a"),
            "the thumbnail double-click opens the same editor"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn clicking_inside_the_text_editor_keeps_the_session(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        let layer_id = open_existing_text_session(window, &content, cx);
        window.press("b", cx);
        let session = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .text_edit
            .clone()
            .expect("the editor is open");
        let (doc_w, doc_h, _) = pixels(&content, cx);
        let at = (
            (session.doc_x + f64::from(session.preview.0) / 2.0) as f32,
            (session.doc_y + f64::from(session.preview.1) / 2.0) as f32,
        );
        click_doc_at(window, (doc_w, doc_h), at, cx);
        assert_eq!(
            content.read(cx).text_edit_content_for_test(cx).as_deref(),
            Some("ab"),
            "a click inside the edit box keeps the session"
        );
        assert_eq!(
            content
                .read(cx)
                .text_layer_content_for_test(&layer_id)
                .as_deref(),
            Some("a"),
            "the layer is not committed by an inside click"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn ctrl_z_undoes_typing_inside_the_text_editor(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        open_existing_text_session(window, &content, cx);
        window.press("b", cx);
        assert_eq!(
            content.read(cx).text_edit_content_for_test(cx).as_deref(),
            Some("ab")
        );
        window.press("ctrl-z", cx);
        assert_eq!(
            content.read(cx).text_edit_content_for_test(cx).as_deref(),
            Some("a"),
            "Ctrl+Z undoes the typed character inside the editor"
        );
        window.press("ctrl-z", cx);
        assert_eq!(
            content.read(cx).text_edit_content_for_test(cx).as_deref(),
            Some("a"),
            "the undo stack stops at the session's opening text"
        );
        window.press("ctrl-shift-z", cx);
        assert_eq!(
            content.read(cx).text_edit_content_for_test(cx).as_deref(),
            Some("ab"),
            "Ctrl+Shift+Z redoes the character"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn a_live_text_edit_leaves_no_stale_gpu_glyph_layer(cx: &mut gpui_kit::TestAppContext) {
    use photrez_gpu::FrameSource;

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        let layer_id = open_existing_text_session(window, &content, cx);
        let block_id = |content: &Entity<App>, cx: &mut gpui_kit::App| {
            content.update(cx, |app, _| {
                let doc_id = app.active_document.as_ref()?.doc_id.clone();
                let loaded = app.sessions.get(&doc_id)?.loaded_document();
                let view = loaded.content_snapshot();
                let frame = app.gpu_viewport.frame(&view, &loaded.document)?;
                let index = frame.index_of(Some(&layer_id))?;
                frame.tile_block_id(index, 0, 0)
            })
        };
        let committed_before = block_id(&content, cx).expect("the text layer has a GPU tile");
        window.press("b", cx);
        assert_eq!(
            content.read(cx).text_edit_content_for_test(cx).as_deref(),
            Some("ab"),
            "the session buffer grew"
        );
        assert_eq!(
            content
                .read(cx)
                .text_layer_content_for_test(&layer_id)
                .as_deref(),
            Some("a"),
            "typing does not commit to the layer"
        );
        assert_eq!(
            block_id(&content, cx),
            Some(committed_before),
            "the live buffer is an overlay, not a document edit"
        );
        window.press("ctrl-enter", cx);
        window.render_frame(cx);
        assert_eq!(
            content
                .read(cx)
                .text_layer_content_for_test(&layer_id)
                .as_deref(),
            Some("ab")
        );
        assert_ne!(
            block_id(&content, cx),
            Some(committed_before),
            "the committed glyphs replace the cached layer"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn a_text_preview_rebuilds_a_stale_canvas_before_reading_it(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        open_existing_text_session(window, &content, cx);
        // A healthy GPU viewport leaves the CPU canvas stale after an edit.
        content.update(cx, |app, _| {
            app.active_document
                .as_mut()
                .expect("an active document")
                .canvas_stale = true;
        });
        window.press("b", cx);
        assert!(
            !content
                .read(cx)
                .active_document
                .as_ref()
                .expect("an active document")
                .canvas_stale,
            "the preview rebuilds the canvas before reading its tiles"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn switching_tools_commits_an_open_text_session(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        let layer_id = open_existing_text_session(window, &content, cx);
        window.press("b", cx);
        window.click("brush", cx);
        window.render_frame(cx);
        assert!(
            content.read(cx).text_edit_content_for_test(cx).is_none(),
            "a tool switch closes the text session"
        );
        assert_eq!(
            content
                .read(cx)
                .text_layer_content_for_test(&layer_id)
                .as_deref(),
            Some("ab"),
            "a tool switch commits the typed text"
        );
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_tool,
            ToolId::Brush,
            "the selected tool still becomes active"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn switching_tabs_commits_an_open_text_session_to_its_document(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("first document");
        });
        let first_doc = content
            .read(cx)
            .active_document_id_for_test()
            .expect("first document id");
        content.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("second document");
        });
        let second_doc = content
            .read(cx)
            .active_document_id_for_test()
            .expect("second document id");
        content.update(cx, |app, cx| {
            app.activate_document(&first_doc, cx)
                .expect("first document activates");
        });
        window.render_frame(cx);
        let layer_id = open_existing_text_session(window, &content, cx);
        window.press("b", cx);
        content.update(cx, |app, cx| {
            app.activate_document(&second_doc, cx)
                .expect("second document activates");
        });
        window.render_frame(cx);
        assert!(
            content.read(cx).text_edit_content_for_test(cx).is_none(),
            "a tab switch closes the text session"
        );
        let text = content
            .read(cx)
            .sessions
            .get(&first_doc)
            .map(|session| session.loaded_document().content_snapshot())
            .and_then(|content| content.layers.iter().find(|layer| layer.id == layer_id))
            .and_then(|layer| layer.text_data.as_ref())
            .map(|data| data.content.clone());
        assert_eq!(
            text.as_deref(),
            Some("ab"),
            "the text is committed to the document that owns the layer"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn undo_while_editing_text_cancels_the_session_without_stepping_history(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        let layer_id = open_existing_text_session(window, &content, cx);
        window.press("b", cx);
        let cursor_before = content
            .read(cx)
            .active_core_history_cursor_for_test()
            .expect("the fixture has history");
        content.update(cx, |app, cx| {
            app.undo_document_action(&crate::app::history::UndoDocument, cx);
        });
        window.render_frame(cx);
        assert!(
            content.read(cx).text_edit_content_for_test(cx).is_none(),
            "undo closes the text session"
        );
        assert_eq!(
            content
                .read(cx)
                .active_core_history_cursor_for_test()
                .expect("the fixture has history"),
            cursor_before,
            "undo during a text edit does not step document history"
        );
        assert_eq!(
            content
                .read(cx)
                .text_layer_content_for_test(&layer_id)
                .as_deref(),
            Some("a"),
            "cancelling an existing text session keeps the original text"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn deleting_the_edited_text_layer_closes_the_session(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        open_existing_text_session(window, &content, cx);
        window.press("b", cx);
        let before = content
            .read(cx)
            .active_core_layer_count_for_test()
            .expect("layer count");
        content.update(cx, |app, cx| app.delete_selected_layer(cx));
        window.render_frame(cx);
        assert!(
            content.read(cx).text_edit_content_for_test(cx).is_none(),
            "deleting the edited layer closes the text session"
        );
        assert_eq!(
            content
                .read(cx)
                .active_core_layer_count_for_test()
                .expect("layer count"),
            before - 1,
            "the layer is gone"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn cancelling_an_existing_text_session_keeps_the_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        let layer_id = open_existing_text_session(window, &content, cx);
        window.press("b", cx);
        let before = content
            .read(cx)
            .active_core_layer_count_for_test()
            .expect("layer count");
        content.update(cx, |app, cx| {
            let _ = app.cancel_text_edit(cx);
        });
        window.render_frame(cx);
        assert!(
            content.read(cx).text_edit_content_for_test(cx).is_none(),
            "cancel closes the session"
        );
        assert_eq!(
            content
                .read(cx)
                .active_core_layer_count_for_test()
                .expect("layer count"),
            before,
            "cancelling an existing text session keeps its layer"
        );
        assert_eq!(
            content
                .read(cx)
                .text_layer_content_for_test(&layer_id)
                .as_deref(),
            Some("a"),
            "the original text survives cancel"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn mounted_shape_renders_into_the_exported_png(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(96, 96, cx).expect("blank document");
            app.state_for_test().update(cx, |state, _| {
                state.active_tool = ToolId::Shape;
                state.fg_color = [0, 0, 0, 255];
                state.shape_kind = photrez_core::document::layer_params::ShapeKind::Rect;
            });
        });
        window.render_frame(cx);
        drag_doc(window, (96, 96), (16.0, 16.0), (80.0, 80.0), cx);
        let exported = directory.path().join("shape-export.png");
        content
            .update(cx, |app, cx| app.export_to_path_for_test(&exported, cx))
            .expect("shape document exports");
        let image = ::image::open(&exported)
            .expect("exported PNG opens")
            .to_rgba8();
        let ink = image
            .pixels()
            .filter(|pixel| pixel[0] < 100 && pixel[1] < 100 && pixel[2] < 100)
            .count();
        assert!(ink > 100, "the exported PNG contains the shape");
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn text_preview_keeps_the_transparent_background(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_new_named_document(
                "Blank".to_string(),
                160,
                96,
                crate::state::NewDocBackground::Transparent,
                cx,
            )
            .expect("transparent document");
            app.state_for_test().update(cx, |state, _| {
                state.active_tool = ToolId::Text;
                state.fg_color = [0, 0, 0, 255];
            });
        });
        window.render_frame(cx);
        drag_doc(window, (160, 96), (24.0, 24.0), (24.0, 24.0), cx);
        tab_to_canvas(window, cx);
        window.press("h", cx);
        window.press("i", cx);
        window.render_frame(cx);

        let rects = content.read(cx).preview_patch_rects_for_test();
        let (x, y, width, height) = *rects.first().expect("typing installs a preview patch");
        let mut clear = 0;
        let mut ink = 0;
        for pixel_y in y..y + height {
            for pixel_x in x..x + width {
                match content.read(cx).preview_pixel_for_test(pixel_x, pixel_y) {
                    Some(pixel) if pixel[3] == 0 => clear += 1,
                    Some(pixel) if pixel[3] == 255 => ink += 1,
                    _ => {}
                }
            }
        }
        assert!(ink > 0, "the typed glyphs paint");
        assert!(
            clear > 0,
            "the transparent background stays transparent: {clear} clear of {}",
            width * height
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn text_preview_clips_to_the_canvas_edge(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(100, 80, cx).expect("blank document");
            app.state_for_test().update(cx, |state, _| {
                state.active_tool = ToolId::Text;
                state.fg_color = [0, 0, 0, 255];
            });
        });
        window.render_frame(cx);
        drag_doc(window, (100, 80), (92.0, 40.0), (92.0, 40.0), cx);
        tab_to_canvas(window, cx);
        for _ in 0..4 {
            window.press("h", cx);
        }
        window.render_frame(cx);

        let rects = content.read(cx).preview_patch_rects_for_test();
        assert!(
            !rects.is_empty(),
            "a preview that overflows the canvas still paints its visible part"
        );
        for (x, y, width, height) in rects {
            assert!(
                x + width <= 100 && y + height <= 80,
                "clipped to the canvas"
            );
        }
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn clearing_existing_text_erases_the_preview_instead_of_ghosting(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(160, 96, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        drag_doc(window, (160, 96), (20.0, 20.0), (20.0, 20.0), cx);
        tab_to_canvas(window, cx);
        window.press("h", cx);
        window.press("h", cx);
        content.update(cx, |app, cx| {
            let _ = app.commit_text_edit(cx);
        });
        window.render_frame(cx);

        let ink_at = (0..96u32)
            .flat_map(|y| (0..160u32).map(move |x| (x, y)))
            .find(|(x, y)| {
                content
                    .read(cx)
                    .active_composite_pixel_for_test(*x, *y)
                    .is_some_and(|pixel| pixel[0] < 100 && pixel[1] < 100 && pixel[2] < 100)
            })
            .expect("the committed text has ink");
        let layer_id = content
            .read(cx)
            .text_layer_id_for_test()
            .expect("the text layer exists");
        let data = content
            .read(cx)
            .text_layer_data_for_test()
            .expect("the layer is text");
        let origin = content
            .read(cx)
            .selected_layer_for_cursor(cx)
            .expect("the text layer is selected")
            .1
            .transform;
        content.update(cx, |app, cx| {
            app.begin_text_edit_existing(layer_id, origin.x, origin.y, data, cx)
        });
        tab_to_canvas(window, cx);
        window.press("backspace", cx);
        window.press("backspace", cx);
        window.render_frame(cx);

        let pixel = content
            .read(cx)
            .preview_pixel_for_test(ink_at.0, ink_at.1)
            .expect("the cleared draft still patches the committed text bounds");
        assert!(
            pixel[3] == 0 || (pixel[0] > 200 && pixel[1] > 200 && pixel[2] > 200),
            "the old glyphs are erased, not ghosted: {pixel:?}"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn gpu_healthy_text_typing_skips_the_sync_cpu_composite(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, _| app.gpu_viewport.force_healthy_for_test());
        set_tool(&content, cx, ToolId::Text, 1.0);
        let (width, height, _) = pixels(&content, cx);
        drag_doc(window, (width, height), (0.5, 0.5), (0.5, 0.5), cx);
        tab_to_canvas(window, cx);
        let before = content.read(cx).full_composites_for_test();
        window.press("h", cx);
        window.press("i", cx);
        assert_eq!(
            content.read(cx).text_edit_content_for_test(cx).as_deref(),
            Some("hi")
        );
        assert_eq!(
            content.read(cx).full_composites_for_test(),
            before,
            "live text typing never rebuilds the CPU base under a healthy GPU"
        );
        content.update(cx, |app, cx| app.commit_text_edit(cx).unwrap());
        assert_eq!(
            content.read(cx).canvas_stale_for_test(),
            Some(true),
            "the GPU-healthy text commit leaves the CPU base stale"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn the_text_preview_replaces_the_stale_base_tile(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_new_named_document(
                "Blank".to_string(),
                160,
                96,
                crate::state::NewDocBackground::Transparent,
                cx,
            )
            .expect("transparent document");
            app.state_for_test().update(cx, |state, _| {
                state.active_tool = ToolId::Text;
                state.fg_color = [0, 0, 0, 255];
            });
        });
        window.render_frame(cx);
        drag_doc(window, (160, 96), (20.0, 20.0), (20.0, 20.0), cx);
        tab_to_canvas(window, cx);
        window.press("h", cx);
        window.press("h", cx);
        content.update(cx, |app, cx| {
            let _ = app.commit_text_edit(cx);
        });
        window.render_frame(cx);

        let stale_base: Vec<_> = crate::display::canvas_bridge::display_images(
            &content
                .read(cx)
                .active_document
                .as_ref()
                .expect("active document")
                .canvas,
        );
        assert!(
            !stale_base.is_empty(),
            "the committed text paints a base tile"
        );
        let layer_id = content
            .read(cx)
            .text_layer_id_for_test()
            .expect("the text layer exists");
        let data = content
            .read(cx)
            .text_layer_data_for_test()
            .expect("the layer is text");
        let origin = content
            .read(cx)
            .selected_layer_for_cursor(cx)
            .expect("the text layer is selected")
            .1
            .transform;
        content.update(cx, |app, cx| {
            app.begin_text_edit_existing(layer_id, origin.x, origin.y, data, cx)
        });
        tab_to_canvas(window, cx);
        window.press("backspace", cx);
        window.press("backspace", cx);
        window.render_frame(cx);

        let preview_rects = content.read(cx).preview_patch_rects_for_test();
        assert!(
            !preview_rects.is_empty(),
            "the cleared draft still patches the committed bounds"
        );
        let painted = crate::display::canvas_bridge::display_images(
            &content
                .read(cx)
                .active_document
                .as_ref()
                .expect("active document")
                .canvas,
        );
        for (rect, image) in stale_base {
            let covered = preview_rects.iter().any(|(x, y, width, height)| {
                let (x, y, width, height) = (*x, *y, *width, *height);
                rect.x < x + width
                    && x < rect.x + rect.width
                    && rect.y < y + height
                    && y < rect.y + rect.height
            });
            if !covered {
                continue;
            }
            assert!(
                !painted.iter().any(|(painted_rect, painted_image)| {
                    *painted_rect == rect && std::sync::Arc::ptr_eq(painted_image, &image)
                }),
                "the stale base tile under the preview is suppressed"
            );
        }
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn a_gpu_refusal_reinstalls_the_text_preview(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        open_existing_text_session(window, &content, cx);
        content.update(cx, |app, _| app.discard_text_preview());
        assert!(
            content.read(cx).preview_patch_rects_for_test().is_empty(),
            "the preview is gone before recovery"
        );
        content.update(cx, |app, cx| {
            app.recover_cpu_after_gpu_refusal(cx);
        });
    })
    .expect("test window remains open");
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(
            !content.read(cx).preview_patch_rects_for_test().is_empty(),
            "the draft is reinstalled on the CPU after a GPU refusal"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn closing_the_window_commits_an_open_text_session(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        let layer_id = open_existing_text_session(window, &content, cx);
        window.press("b", cx);
        assert_eq!(
            content
                .read(cx)
                .text_layer_content_for_test(&layer_id)
                .as_deref(),
            Some("a"),
            "the draft is not committed yet"
        );
        content.update(cx, |app, cx| app.close_window_from_title_bar(window, cx));
        assert!(
            content.read(cx).text_edit_content_for_test(cx).is_none(),
            "the close resolves the text session"
        );
        assert_eq!(
            content
                .read(cx)
                .text_layer_content_for_test(&layer_id)
                .as_deref(),
            Some("ab"),
            "the typed text reaches the layer before the dirty check"
        );
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            Some(crate::state::DialogId::DirtyClose),
            "the newly dirty document is prompted for, not closed silently"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn the_shared_close_check_commits_an_open_text_session(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        let layer_id = open_existing_text_session(window, &content, cx);
        window.press("b", cx);
        assert_eq!(
            content
                .read(cx)
                .text_layer_content_for_test(&layer_id)
                .as_deref(),
            Some("a"),
            "the draft is not committed yet"
        );
        let closed = content.update(cx, |app, cx| app.should_close_window(cx));
        assert!(!closed, "the platform close request is refused");
        assert_eq!(
            content
                .read(cx)
                .text_layer_content_for_test(&layer_id)
                .as_deref(),
            Some("ab"),
            "the native close path commits the draft too"
        );
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            Some(crate::state::DialogId::DirtyClose),
            "the newly dirty document is prompted for"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn a_whitespace_only_draft_still_patches_the_canvas(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        open_existing_text_session(window, &content, cx);
        window.press("backspace", cx);
        window.press("space", cx);
        assert_eq!(
            content.read(cx).text_edit_content_for_test(cx).as_deref(),
            Some(" "),
            "the draft is a single space"
        );
        assert!(
            !content.read(cx).preview_patch_rects_for_test().is_empty(),
            "the blank draft still patches over the committed glyphs"
        );
    })
    .expect("test window remains open");
}

/// The titlebar Undo follows the live text session instead of closing it.
#[gpui_kit::test]
fn titlebar_undo_edits_a_text_draft_instead_of_closing_it(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        open_existing_text_session(window, &content, cx);
        window.press("b", cx);
        assert_eq!(
            content.read(cx).text_edit_content_for_test(cx).as_deref(),
            Some("ab")
        );
        window.click("undo", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).text_edit_content_for_test(cx).as_deref(),
            Some("a"),
            "the button undoes the draft"
        );
        window.click("redo", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).text_edit_content_for_test(cx).as_deref(),
            Some("ab"),
            "the redo button is live from the draft's redo stack"
        );
    })
    .expect("test window remains open");
}

/// An open color picker outranks the text draft's own undo for history chords.
#[gpui_kit::test]
fn the_color_picker_blocks_history_chords_over_a_text_draft(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        open_existing_text_session(window, &content, cx);
        window.press("b", cx);
        window.click("fg-swatch", cx);
        window.render_frame(cx);
        assert!(window.find("color-picker").visible());
        window.press("ctrl-z", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).text_edit_content_for_test(cx).as_deref(),
            Some("ab"),
            "the picker owns the chord, so the draft is untouched"
        );
    })
    .expect("test window remains open");
}

/// Re-editing Point text starts from its real ink, not a 24x24 hit box.
#[gpui_kit::test]
fn re_editing_point_text_pre_measures_its_ink(cx: &mut gpui_kit::TestAppContext) {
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
        content.update(cx, |app, cx| {
            let id = app.text_layer_id_for_test().expect("text layer");
            let data = app.text_layer_data_for_test().expect("text data");
            let expected = photrez_core::render::rasterize_text_preview(&data, Some(crate::INTER))
                .map(|(width, height, _)| (width, height))
                .expect("the committed text has ink");
            app.begin_text_edit_existing(id, 0.0, 0.0, data, cx);
            assert_eq!(
                app.text_edit_preview_for_test(cx),
                Some(expected),
                "the re-edit pre-measures the ink"
            );
        });
    })
    .expect("test window remains open");
}

/// The Text tool forwards the bar's decoration defaults into the new layer.
#[gpui_kit::test]
fn new_text_forwards_underline_strikethrough_and_uppercase(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Text, 1.0);
        set_state(&content, cx, |state| {
            state.text_underline = true;
            state.text_strikethrough = true;
            state.text_uppercase = true;
        });
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        drag_doc(window, (w, h), (0.5, 0.5), (0.5, 0.5), cx);
        tab_to_canvas(window, cx);
        window.press("h", cx);
        window.press("i", cx);
        window.press("ctrl-enter", cx);
        window.render_frame(cx);
        let data = content
            .read(cx)
            .text_layer_data_for_test()
            .expect("the text layer exists");
        assert_eq!(data.underline, Some(true));
        assert_eq!(data.strikethrough, Some(true));
        assert_eq!(data.uppercase, Some(true));
    })
    .expect("test window remains open");
}

/// Up/Down keep the column, Ctrl+Left/Right jump words, Shift extends.
#[gpui_kit::test]
fn the_text_editor_moves_by_line_and_word(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        drag_doc(window, (w, h), (0.5, 0.5), (0.5, 0.5), cx);
        tab_to_canvas(window, cx);
        for key in ["o", "n", "e", "enter", "t", "w", "o"] {
            window.press(key, cx);
        }
        let caret = |content: &Entity<App>, cx: &gpui_kit::App| {
            content
                .read(cx)
                .text_edit_caret_for_test(cx)
                .expect("editor open")
                .0
        };
        assert_eq!(caret(&content, cx), 7);
        window.press("ctrl-left", cx);
        assert_eq!(caret(&content, cx), 4, "Ctrl+Left jumps to the word start");
        window.press("ctrl-right", cx);
        assert_eq!(caret(&content, cx), 7, "Ctrl+Right jumps past the word");
        window.press("up", cx);
        assert_eq!(caret(&content, cx), 3, "up lands at the end of line one");
        window.press("shift-left", cx);
        let (caret_after, anchor) = content
            .read(cx)
            .text_edit_caret_for_test(cx)
            .expect("editor open");
        assert_eq!(anchor, Some(3), "Shift extends from the old caret");
        assert!(caret_after < 3);
    })
    .expect("test window remains open");
}

/// A click inside the editor box places the caret at the nearest boundary.
#[gpui_kit::test]
fn clicking_inside_the_text_box_places_the_caret(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        drag_doc(window, (w, h), (0.5, 0.5), (0.5, 0.5), cx);
        tab_to_canvas(window, cx);
        for key in ["h", "e", "l", "l", "o"] {
            window.press(key, cx);
        }
        window.render_frame(cx);
        let bounds = window.find("text-editor-box").bounds();
        window.click_at(
            "text-editor-box",
            gpui_kit::point(gpui_kit::px(1.0), gpui_kit::px(2.0)),
            cx,
        );
        let caret = |content: &Entity<App>, cx: &gpui_kit::App| {
            content
                .read(cx)
                .text_edit_caret_for_test(cx)
                .expect("editor open")
                .0
        };
        assert_eq!(
            caret(&content, cx),
            0,
            "a left click sits before the first glyph"
        );
        // Stay inside the canvas clip: the fitted page is small in the viewport.
        window.click_at(
            "text-editor-box",
            gpui_kit::point(bounds.size.width * 0.6, gpui_kit::px(2.0)),
            cx,
        );
        let caret_after = caret(&content, cx);
        assert!(
            (2..=4).contains(&caret_after),
            "a click 60% across the box lands near the middle glyph: {caret_after}"
        );

        // A drag selects a block from the press to the pointer.
        let origin = bounds.origin;
        window.drag(
            origin + gpui_kit::point(gpui_kit::px(2.0), gpui_kit::px(2.0)),
            origin + gpui_kit::point(bounds.size.width * 0.5, gpui_kit::px(2.0)),
            cx,
        );
        let (dragged, anchor) = content
            .read(cx)
            .text_edit_caret_for_test(cx)
            .expect("editor open");
        assert!(anchor.is_some(), "the drag anchors a selection");
        assert!(
            dragged > anchor.unwrap_or(0),
            "the drag extends past its anchor: anchor={anchor:?} caret={dragged}"
        );

        // A double click selects the word under the pointer.
        window.double_click("text-editor-box", cx);
        let (_, anchor) = content
            .read(cx)
            .text_edit_caret_for_test(cx)
            .expect("editor open");
        assert!(anchor.is_some(), "the double click selects a word");
    })
    .expect("test window remains open");
}

/// A locked Text layer refuses typography edits at the shared entry point.
#[gpui_kit::test]
fn a_locked_text_layer_refuses_typography_edits(cx: &mut gpui_kit::TestAppContext) {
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
        let id = content
            .read(cx)
            .text_layer_id_for_test()
            .expect("text layer");
        content.update(cx, |app, cx| app.toggle_layer_locked(id, cx));
        content.update(cx, |app, cx| {
            let result = app.edit_selected_text(cx, |data| data.font_size = 10.0);
            assert!(result.is_err(), "a locked layer refuses the edit");
        });
    })
    .expect("test window remains open");
}
