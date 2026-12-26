use super::*;
use gpui_kit::test::TestWindowExt as _;

fn write_test_png(path: &Path, rgba: &[u8]) {
    let bytes = photrez_core::pixel::export::encode_image(2, 1, rgba, "png", 100)
        .expect("test PNG encodes");
    std::fs::write(path, bytes).expect("test PNG writes");
}

#[gpui_kit::test]
fn opening_flat_png_preserves_source_path_for_direct_ctrl_s(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let image_path = directory.path().join("photo.png");
    write_test_png(&image_path, &[10, 20, 30, 255, 40, 50, 60, 255]);
    let file_io = Arc::new(
        LocalFileIo::new(directory.path(), directory.path().join("approvals.json"))
            .expect("local file boundary opens"),
    );
    let (window, content) = mount_app(cx, None, Some(file_io));

    content.update(cx, |app, cx| {
        app.open_path_file(&image_path, cx).expect("flat PNG opens");
        app.mark_active_document_dirty_for_test()
            .expect("active session accepts an edit");
    });

    cx.update_window(window.into(), |_, window, cx| {
        window.press("ctrl-s", cx);
    })
    .expect("test window remains open");
    cx.run_until_parked();

    assert!(
        !cx.did_prompt_for_new_path(),
        "1-layer flat PNG must save directly on Ctrl+S without prompting Save As"
    );
    content.update(cx, |app, _| {
        assert_eq!(
            app.active_document_save_state_for_test(),
            Some((1, 1, false)),
            "direct Ctrl+S on 1-layer PNG must clear dirty"
        );
    });
}

#[gpui_kit::test]
fn quick_export_opens_save_picker_directly_and_shows_success_toast(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let output_path = directory.path().join("quick-out.png");

    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            app.choose_select("tab-export", 0, cx);
            assert_ne!(
                app.state_for_test().read(cx).active_dialog,
                Some(crate::state::DialogId::Export),
                "Quick Export must not open the Export dialog"
            );
        });
    })
    .expect("test window remains open");

    assert!(
        cx.did_prompt_for_new_path(),
        "Quick Export must immediately open the native save picker"
    );
    cx.simulate_new_path_selection({
        let output_path = output_path.clone();
        move |_| Some(output_path)
    });
    cx.run_until_parked();

    assert!(output_path.is_file(), "Quick Export must write the PNG");
    content.update(cx, |app, cx| {
        let toasts = &app.state_for_test().read(cx).toasts;
        assert!(
            toasts
                .iter()
                .any(|toast| toast.message.contains("quick-out.png")),
            "Quick Export must show a success toast naming the exported file; got {toasts:?}"
        );
    });
}

#[gpui_kit::test]
fn ctrl_w_and_tab_close_commit_text_draft_before_dirty_check(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, source) = mount_fixture_app(cx, &directory);

    let (layer_id, data) = content.update(cx, |app, cx| {
        let doc_id = app.active_document_id_for_test().expect("active doc");
        let text_data = photrez_core::document::layer_params::TextData {
            content: "Original".to_string(),
            ..Default::default()
        };
        app.apply_doc_command(
            &doc_id,
            photrez_core::protocol::Command::AddLayer {
                id: "text-1".to_string(),
                name: "Text".to_string(),
                width: 100.0,
                height: 40.0,
                index: 0,
                x: Some(0.0),
                y: Some(0.0),
                layer_type: Some(photrez_core::document::content::LayerType::Text),
                shape_params: None,
                text_data: Some(text_data.clone()),
            },
            cx,
        )
        .expect("add text layer");
        app.save_to_path_for_test(&source, cx)
            .expect("save clean fixture with text layer");
        ("text-1".to_string(), text_data)
    });

    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.begin_text_edit_existing(layer_id.clone(), 0.0, 0.0, data.clone(), cx);
            app.state_for_test().update(cx, |state, _| {
                state
                    .text_edit
                    .as_mut()
                    .expect("text edit session is open")
                    .content
                    .push_str(" draft");
            });
        });
        window.press("ctrl-w", cx);
    })
    .expect("test window remains open");

    content.update(cx, |app, cx| {
        assert_eq!(
            app.state_for_test().read(cx).active_dialog,
            Some(crate::state::DialogId::DirtyClose),
            "Ctrl+W must commit live text draft and prompt DirtyClose"
        );
        app.dirty_close_cancel(cx);
        assert!(
            app.active_document_id_for_test().is_some(),
            "document stays open after cancel"
        );
    });
}

#[gpui_kit::test]
fn new_blank_document_starts_clean_and_enforces_max_documents(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let file_io = Arc::new(
        LocalFileIo::new(directory.path(), directory.path().join("approvals.json"))
            .expect("local file boundary opens"),
    );
    let (window, content) = mount_app(cx, None, Some(file_io));

    content.update(cx, |app, cx| {
        app.create_new_named_document(
            "CleanDoc".to_string(),
            64,
            64,
            crate::state::NewDocBackground::White,
            cx,
        )
        .expect("blank document creates");
        let dirty = app
            .active_document_save_state_for_test()
            .map(|(_, _, dirty)| dirty);
        assert_eq!(
            dirty,
            Some(false),
            "a newly created blank document must start clean"
        );
    });

    cx.update_window(window.into(), |_, window, cx| {
        window.press("ctrl-w", cx);
    })
    .expect("test window remains open");

    content.update(cx, |app, cx| {
        assert_eq!(
            app.state_for_test().read(cx).active_dialog,
            None,
            "closing an untouched new document must not prompt DirtyClose"
        );
        assert!(app.open_tab_ids_for_test().is_empty());

        for idx in 0..crate::app::cross_doc::MAX_DOCUMENTS {
            app.create_new_named_document(
                format!("Doc {idx}"),
                32,
                32,
                crate::state::NewDocBackground::White,
                cx,
            )
            .expect("document within limit creates");
        }
        let err = app
            .create_new_named_document(
                "Doc 17".to_string(),
                32,
                32,
                crate::state::NewDocBackground::White,
                cx,
            )
            .expect_err("17th document must be refused");
        assert!(
            err.contains("16"),
            "workspace full error must mention max limit: {err}"
        );
        assert_eq!(
            app.open_tab_ids_for_test().len(),
            crate::app::cross_doc::MAX_DOCUMENTS
        );
    });
}

#[gpui_kit::test]
fn multi_file_drop_creates_one_history_step(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let p1 = directory.path().join("a.png");
    let p2 = directory.path().join("b.png");
    let p3 = directory.path().join("c.png");
    write_test_png(&p1, &[255, 0, 0, 255, 255, 0, 0, 255]);
    write_test_png(&p2, &[0, 255, 0, 255, 0, 255, 0, 255]);
    write_test_png(&p3, &[0, 0, 255, 255, 0, 0, 255, 255]);

    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let canvas_center = content.update(cx, |app, cx| {
            let bounds = app.canvas_bounds.get().expect("canvas bounds");
            let file_io = app.file_io.clone().expect("file_io");
            for p in [&p1, &p2, &p3] {
                file_io.approve_path(p).expect("approve");
            }
            let pos = bounds.center();
            app.stage_dropped_paths(vec![p1.clone(), p2.clone(), p3.clone()], pos);
            app.submit_dropped_paths(cx);
            pos
        });
        let _ = canvas_center;
    })
    .expect("test window remains open");

    content.update(cx, |app, _| {
        let doc_id = app.active_document_id_for_test().expect("active doc");
        let layer_count = app
            .sessions
            .get(&doc_id)
            .expect("session")
            .loaded_document()
            .content_snapshot()
            .layers
            .len();
        assert_eq!(
            layer_count, 4,
            "3 dropped files added on top of 1 existing layer"
        );
        let cursor = app
            .sessions
            .get(&doc_id)
            .expect("session")
            .loaded_document()
            .document
            .history_cursor();
        assert_eq!(
            cursor, 1,
            "dropping 3 files must record 1 history step, got cursor {cursor}"
        );
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.press("ctrl-z", cx);
    })
    .expect("test window remains open");
    content.update(cx, |app, _| {
        let doc_id = app.active_document_id_for_test().expect("active doc");
        let layer_count = app
            .sessions
            .get(&doc_id)
            .expect("session")
            .loaded_document()
            .content_snapshot()
            .layers
            .len();
        assert_eq!(layer_count, 1, "1x Undo must remove all 3 dropped layers");
    });
}

#[gpui_kit::test]
fn dropping_image_on_tab_bar_opens_new_tab(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let image_path = directory.path().join("tab-drop.png");
    write_test_png(&image_path, &[100, 120, 140, 255, 160, 180, 200, 255]);

    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            let file_io = app.file_io.clone().expect("file_io");
            file_io.approve_path(&image_path).expect("approve");
            let bounds = app.canvas_bounds.get().expect("canvas bounds");
            // Tab bar sits above the option bar & canvas, inside [46..84) y.
            let tab_bar_point =
                gpui_kit::point(bounds.origin.x + gpui_kit::px(60.0), gpui_kit::px(60.0));
            app.stage_dropped_paths(vec![image_path.clone()], tab_bar_point);
            app.submit_dropped_paths(cx);
        });
    })
    .expect("test window remains open");

    content.update(cx, |app, _| {
        assert_eq!(
            app.open_tab_ids_for_test().len(),
            2,
            "dropping an image on the tab bar must open a new document tab"
        );
    });
}

#[gpui_kit::test]
fn open_recent_prunes_missing_file_from_list(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let missing = directory.path().join("deleted.ptz");
    std::fs::write(&missing, BOUNDED_RASTER).expect("write temp file");
    let file_io = Arc::new(
        LocalFileIo::new(directory.path(), directory.path().join("approvals.json"))
            .expect("local file boundary opens"),
    );
    let (_window, content) = mount_app(cx, None, Some(file_io));

    content.update(cx, |app, cx| {
        app.record_recent_file(&missing, cx);
        assert_eq!(app.state_for_test().read(cx).recent_files.len(), 1);
    });
    std::fs::remove_file(&missing).expect("delete file");

    content.update(cx, |app, cx| {
        app.open_recent_path(&missing.to_string_lossy(), cx);
    });
    cx.run_until_parked();

    content.update(cx, |app, cx| {
        assert!(
            app.state_for_test().read(cx).recent_files.is_empty(),
            "missing recent file must be pruned from the list"
        );
    });
}

#[gpui_kit::test]
fn save_as_flat_on_multilayer_prompts_flatten_and_writes_ptz_backup(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let out_png = directory.path().join("flattened.png");
    let expected_backup = directory.path().join("flattened.ptz");

    content.update(cx, |app, cx| {
        let doc_id = app.active_document_id_for_test().expect("active doc");
        app.seed_layer(&doc_id, "extra-layer", 2, 1, vec![255; 8])
            .expect("seed extra layer");
        app.apply_doc_command(
            &doc_id,
            photrez_core::protocol::Command::AddLayer {
                id: "extra-layer".to_string(),
                name: "Layer 2".to_string(),
                width: 2.0,
                height: 1.0,
                index: 0,
                x: Some(0.0),
                y: Some(0.0),
                layer_type: Some(photrez_core::document::content::LayerType::Raster),
                shape_params: None,
                text_data: None,
            },
            cx,
        )
        .expect("second layer adds");
    });

    cx.update_window(window.into(), |_, window, cx| {
        window.press("ctrl-shift-s", cx);
    })
    .expect("test window remains open");
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection({
        let out_png = out_png.clone();
        move |_| Some(out_png)
    });
    cx.run_until_parked();

    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let state = content.read(cx).state_for_test().read(cx);
        assert_eq!(
            state.active_dialog,
            Some(crate::state::DialogId::SaveFlattenConfirm),
            "multi-layer Save As to PNG must open flatten confirmation"
        );
        assert!(
            state
                .save_flatten
                .as_ref()
                .is_some_and(|flatten| flatten.save_ptz_backup),
            "backup .ptz checkbox must default to checked"
        );
        window.click("save-flatten-confirm", cx);
    })
    .expect("test window remains open");
    cx.run_until_parked();

    assert!(out_png.is_file(), "flattened PNG must be written");
    assert!(
        expected_backup.is_file(),
        "sibling .ptz backup must be written when checked"
    );
    content.update(cx, |app, cx| {
        assert_eq!(app.state_for_test().read(cx).document_name, "flattened.png");
        let dirty = app
            .active_document_save_state_for_test()
            .map(|(_, _, dirty)| dirty);
        assert_eq!(dirty, Some(false));
    });
}

#[gpui_kit::test]
fn export_dialog_shows_success_banner_after_completion(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let out_png = directory.path().join("dialog-out.png");

    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.export_document_action(&crate::app::ExportDocument, cx);
        });
        window.render_frame(cx);
        window.click("export-confirm", cx);
    })
    .expect("test window remains open");
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection({
        let out_png = out_png.clone();
        move |_| Some(out_png)
    });
    cx.run_until_parked();

    assert!(out_png.is_file());
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let state = content.read(cx).state_for_test().read(cx);
        assert_eq!(state.active_dialog, Some(crate::state::DialogId::Export));
        assert_eq!(state.export_done_name.as_deref(), Some("dialog-out.png"));
        let banner = window.find("export-done-banner").bounds();
        assert!(f32::from(banner.size.height) > 0.0);
    })
    .expect("test window remains open");
}

#[test]
fn cancellable_ptz_write_aborts_without_publishing_archive() {
    let directory = TestDirectory::new();
    let file_io = LocalFileIo::new(directory.path(), directory.path().join("approvals.json"))
        .expect("file boundary opens");
    let target = directory.path().join("cancelled.ptz");
    file_io.approve_path(&target).expect("target approved");
    let loaded = services::document::LoadedDocument::seeded_background(
        "cancel-doc".to_owned(),
        "Cancel".to_owned(),
        4,
        4,
        vec![255; 4 * 4 * 4],
    )
    .expect("seeded doc");
    let snapshot = loaded.save_snapshot().expect("snapshot");
    let cancel = std::sync::atomic::AtomicBool::new(true);
    let err = snapshot
        .write_to_with_hooks(
            &file_io,
            &target,
            &services::save_stream::SaveStream,
            services::save_stream::PublishMode::Replace,
            Some(&cancel),
            None,
        )
        .expect_err("cancelled save must return Cancelled error");
    assert_eq!(err.code(), "E_CANCELLED");
    assert!(!target.exists(), "cancelled save must not publish target");
}
