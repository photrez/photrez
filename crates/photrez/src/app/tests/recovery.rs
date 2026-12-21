//! Autosave and startup recovery: the periodic sweep writes every dirty session,
//! and the prompt at the next start can restore, keep or delete the archives.

use super::*;
use crate::app::SaveDocument;
use crate::services::autosave::{AutosaveStore, INTERVAL_KEY, autosave_interval_secs};
use crate::services::error::ServiceError;
use crate::services::file_io::SaveTarget;
use crate::services::settings::FileSettings;
use crate::state::AutosaveStatus;
use gpui_kit::test::TestWindowExt as _;
mod offer;

#[gpui_kit::test]
fn autosave_writes_dirty_sessions_and_reports_status(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let cache = directory.path().join("autosave-cache");
    std::fs::create_dir(&cache).expect("autosave cache directory");
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            app.mark_active_document_dirty_for_test()
                .expect("the session is dirty");
            app.autosave_now(&cache, cx);
            assert_eq!(
                app.state_for_test().read(cx).autosave_status,
                crate::state::AutosaveStatus::Saved
            );
        });
    })
    .expect("test window remains open");

    let saved = walk_files(&cache);
    assert!(
        saved
            .iter()
            .any(|path| path.extension().and_then(|ext| ext.to_str()) == Some("ptz")),
        "autosave wrote a .ptz: {saved:?}"
    );
}

fn walk_files(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return files;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            files.extend(walk_files(&path));
        } else {
            files.push(path);
        }
    }
    files
}

#[gpui_kit::test]
fn startup_recovery_restores_autosaves_as_unsaved_tabs(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let cache = directory.path().join("recovery-cache");
    let autosave_dir = cache.join("autosave");
    std::fs::create_dir_all(&autosave_dir).expect("autosave directory");
    std::fs::write(
        autosave_dir.join("multi-doc.ptz"),
        super::commands::multi_layer_archive_with(false),
    )
    .expect("recovery archive is written");
    std::fs::write(
        autosave_dir.join("manifest.json"),
        br#"{"multi-doc":"Multi layer|1700000000000"}"#,
    )
    .expect("recovery manifest is written");

    let file_io = Arc::new(
        LocalFileIo::new(directory.path(), directory.path().join("approvals.json"))
            .expect("file boundary opens"),
    );
    let (window, content) = mount_app(cx, None, Some(file_io));
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            app.prepare_recovery_from(&cache, cx);
            {
                let state = app.state_for_test().read(cx);
                assert_eq!(state.active_dialog, Some(crate::state::DialogId::Recovery));
                assert_eq!(state.recovery_entries.len(), 1);
                assert_eq!(state.recovery_entries[0].name, "Multi layer");
            }

            app.restore_autosaves_from(&cache, cx);
            assert_eq!(app.open_tab_ids_for_test(), vec!["multi-doc"]);
            assert!(
                app.active_document_id_for_test()
                    .as_deref()
                    .is_some_and(|id| id == "multi-doc")
            );
            assert_eq!(app.state_for_test().read(cx).active_dialog, None);
            assert_eq!(app.active_core_layer_count_for_test(), Some(2));
            assert!(
                !app.should_close_window(cx),
                "closing an unsaved recovery must offer the dirty-close prompt"
            );
            assert_eq!(
                app.state_for_test().read(cx).active_dialog,
                Some(crate::state::DialogId::DirtyClose)
            );
        });
    })
    .expect("test window remains open");
    assert!(
        !autosave_dir.join("multi-doc.ptz").exists(),
        "restoring removes the recovery archive"
    );
    let manifest = std::fs::read_to_string(autosave_dir.join("manifest.json"))
        .expect("the cleared manifest exists");
    assert_eq!(
        manifest.trim(),
        "{}",
        "the manifest lists no recoverable docs"
    );
}

/// Recovery stays in front of consent, and closing it releases the consent.
#[cfg(feature = "agent-bridge")]
#[gpui_kit::test]
fn agent_consent_waits_until_the_recovery_prompt_closes(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let cache = directory.path().join("recovery-cache");
    let autosave_dir = cache.join("autosave");
    std::fs::create_dir_all(&autosave_dir).expect("autosave directory");
    std::fs::write(
        autosave_dir.join("multi-doc.ptz"),
        super::commands::multi_layer_archive_with(false),
    )
    .expect("recovery archive is written");
    std::fs::write(
        autosave_dir.join("manifest.json"),
        br#"{"multi-doc":"Multi layer|1700000000000"}"#,
    )
    .expect("recovery manifest is written");
    let file_io = Arc::new(
        LocalFileIo::new(directory.path(), directory.path().join("approvals.json"))
            .expect("file boundary opens"),
    );
    let (window, content) = mount_app(cx, None, Some(file_io));
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| app.prepare_recovery_from(&cache, cx));
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            Some(crate::state::DialogId::Recovery)
        );

        // Stand in for `agent_bridge::start` without sockets or env changes.
        // The shared helper must keep Recovery in front after consent lands.
        crate::start_bridge_after_recovery(&content, cx, |app, cx| {
            app.update(cx, |app, cx| {
                app.state_for_test().update(cx, |state, cx| {
                    state.active_dialog = Some(crate::state::DialogId::AgentConsent);
                    cx.notify();
                });
            });
        });
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            Some(crate::state::DialogId::Recovery),
            "the recovery prompt stays in front of consent"
        );

        content.update(cx, |app, cx| {
            app.decline_autosaves(cx);
            assert_eq!(
                app.state_for_test().read(cx).active_dialog,
                Some(crate::state::DialogId::AgentConsent),
                "consent is released when recovery closes"
            );
        });
    })
    .expect("test window remains open");
}

/// One document whose snapshot fails must not freeze the rest of the sweep.
#[gpui_kit::test]
fn autosave_writes_the_other_dirty_sessions_when_one_snapshot_fails(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let cache_root = directory.path().join("cache");
    let autosave_dir = cache_root.join("autosave");
    std::fs::create_dir_all(&autosave_dir).expect("autosave directory");
    // An existing directory sits where "multi-doc"'s archive must be written,
    // so that session's snapshot fails. Its ID sorts first, so it is the
    // session the sweep visits before the mounted fixture document.
    std::fs::create_dir_all(autosave_dir.join("multi-doc.ptz"))
        .expect("the poisoned archive target exists");

    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            app.mark_active_document_dirty_for_test()
                .expect("the first session accepts an edit");
            documents::open_second_document(app, cx, &directory);
            app.mark_active_document_dirty_for_test()
                .expect("the second session accepts an edit");
            assert!(
                app.autosave_dirty_sessions(&cache_root).is_err(),
                "the failed snapshot is reported"
            );
        });
    })
    .expect("test window remains open");

    assert!(
        autosave_dir.join("bounded-raster-doc.ptz").is_file(),
        "a sibling document still gets its snapshot"
    );
    let entries = crate::services::autosave::AutosaveStore::new(&cache_root)
        .list()
        .expect("the manifest reads");
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.doc_id())
            .collect::<Vec<_>>(),
        vec!["bounded-raster-doc"],
        "only the session that wrote an archive is listed"
    );
}

#[gpui_kit::test]
fn recovery_of_one_broken_archive_still_restores_the_others(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let cache = directory.path().join("recovery-partial");
    let autosave_dir = cache.join("autosave");
    std::fs::create_dir_all(&autosave_dir).expect("autosave directory");
    std::fs::write(
        autosave_dir.join("broken-doc.ptz"),
        b"not an archive at all",
    )
    .expect("broken recovery archive is written");
    std::fs::write(
        autosave_dir.join("multi-doc.ptz"),
        super::commands::multi_layer_archive_with(false),
    )
    .expect("good recovery archive is written");
    std::fs::write(
        autosave_dir.join("manifest.json"),
        br#"{"broken-doc":"Broken archive|1700000000000","multi-doc":"Multi layer|1700000000000"}"#,
    )
    .expect("recovery manifest is written");

    let file_io = Arc::new(
        LocalFileIo::new(directory.path(), directory.path().join("approvals.json"))
            .expect("file boundary opens"),
    );
    let (window, content) = mount_app(cx, None, Some(file_io));
    let broken_path = autosave_dir.join("broken-doc.ptz");
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            app.prepare_recovery_from(&cache, cx);
            assert_eq!(
                app.state_for_test().read(cx).recovery_entries.len(),
                2,
                "both archives are offered"
            );

            app.restore_autosaves_from(&cache, cx);
            assert_eq!(
                app.open_tab_ids_for_test(),
                vec!["multi-doc"],
                "a sibling archive must not block the readable one"
            );
            assert_eq!(
                app.state_for_test().read(cx).active_dialog,
                None,
                "the prompt closes once it is answered"
            );
            let status = app
                .state_for_test()
                .read(cx)
                .status_error
                .clone()
                .expect("the failed entry is reported");
            assert!(
                status.contains("1 of 2 restored") && status.contains("Broken archive"),
                "the status names what was restored and what failed: {status}"
            );
        });
    })
    .expect("test window remains open");

    assert!(
        !autosave_dir.join("multi-doc.ptz").exists(),
        "the restored archive is removed"
    );
    assert!(
        broken_path.exists(),
        "the archive that could not be opened is kept for the next start"
    );
    let remaining = crate::services::autosave::AutosaveStore::new(&cache)
        .list()
        .expect("the manifest reads");
    assert_eq!(
        remaining
            .iter()
            .map(|entry| entry.doc_id())
            .collect::<Vec<_>>(),
        vec!["broken-doc"],
        "only the failed entry stays in the manifest"
    );
}

/// Decline is final: the listed archive is discarded so the prompt does not return.
#[gpui_kit::test]
fn declining_recovery_clears_the_offered_autosaves(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let cache = directory.path().join("recovery-decline");
    let autosave_dir = cache.join("autosave");
    std::fs::create_dir_all(&autosave_dir).expect("autosave directory");
    std::fs::write(
        autosave_dir.join("multi-doc.ptz"),
        super::commands::multi_layer_archive_with(false),
    )
    .expect("recovery archive is written");
    std::fs::write(
        autosave_dir.join("manifest.json"),
        br#"{"multi-doc":"Multi layer|1700000000000"}"#,
    )
    .expect("recovery manifest is written");

    let (window, content) = mount_app(cx, None, None::<Arc<dyn FileIo>>);
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            // The production decline reads the app's own cache root, so the
            // prompt is exercised with that root pointed at this test store.
            app.use_autosave_cache_root_for_test(cache.clone());
            app.prepare_recovery_from(&cache, cx);
            app.decline_autosaves(cx);
            let state = app.state_for_test().read(cx);
            assert_eq!(state.active_dialog, None, "the prompt closes");
            assert!(
                state.recovery_entries.is_empty(),
                "the answered offer is no longer listed"
            );
        });
    })
    .expect("test window remains open");

    assert!(
        !autosave_dir.join("multi-doc.ptz").exists(),
        "declining removes the archive it listed"
    );
    let remaining = crate::services::autosave::AutosaveStore::new(&cache)
        .list()
        .expect("the manifest reads");
    assert!(
        remaining.is_empty(),
        "declining clears the manifest entries it listed"
    );
}

/// Escape dismisses without deleting: the destructive answer stays a button.
#[gpui_kit::test]
fn escape_defers_the_recovery_prompt_without_deleting_archives(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let cache = directory.path().join("recovery-escape");
    let autosave_dir = cache.join("autosave");
    std::fs::create_dir_all(&autosave_dir).expect("autosave directory");
    std::fs::write(
        autosave_dir.join("multi-doc.ptz"),
        super::commands::multi_layer_archive_with(false),
    )
    .expect("recovery archive is written");
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0);
    std::fs::write(
        autosave_dir.join("manifest.json"),
        format!(r#"{{"multi-doc":"Multi layer|{now_ms}"}}"#),
    )
    .expect("recovery manifest is written");

    let file_io = Arc::new(
        LocalFileIo::new(directory.path(), directory.path().join("approvals.json"))
            .expect("file boundary opens"),
    );
    let (window, content) = mount_app(cx, None, Some(file_io));
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.use_autosave_cache_root_for_test(cache.clone());
            app.prepare_recovery_from(&cache, cx);
            assert_eq!(
                app.state_for_test().read(cx).active_dialog,
                Some(crate::state::DialogId::Recovery),
                "the prompt opens"
            );
        });
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            Some(crate::state::DialogId::Recovery),
            "the prompt survives the frame"
        );
        window.press("escape", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            None,
            "Escape closes the prompt"
        );
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .recovery_entries
                .is_empty(),
            "Escape clears the listed entries instead of leaving them stale"
        );

        content.update(cx, |app, cx| {
            app.prepare_recovery_from(&cache, cx);
        });
        window.render_frame(cx);
        window.click("dialog-close", cx);
        window.render_frame(cx);
        let state = content.read(cx).state_for_test().read(cx);
        assert_eq!(state.active_dialog, None, "the close box closes the prompt");
        assert!(
            state.recovery_entries.is_empty(),
            "the close box clears the listed entries too"
        );
    })
    .expect("test window remains open");

    assert!(
        autosave_dir.join("multi-doc.ptz").exists(),
        "dismissing must not delete the only copy of unsaved work"
    );
}

fn seed_recovery_store(directory: &TestDirectory, name: &str) -> std::path::PathBuf {
    let cache = directory.path().join(name);
    let autosave_dir = cache.join("autosave");
    std::fs::create_dir_all(&autosave_dir).expect("autosave directory");
    std::fs::write(
        autosave_dir.join("multi-doc.ptz"),
        super::commands::multi_layer_archive_with(false),
    )
    .expect("recovery archive is written");
    std::fs::write(
        autosave_dir.join("manifest.json"),
        br#"{"multi-doc":"Multi layer|1700000000000"}"#,
    )
    .expect("recovery manifest is written");
    cache
}

/// Each button in the recovery prompt must reach the action it names.
#[gpui_kit::test]
fn recovery_prompt_buttons_reach_their_actions(cx: &mut gpui_kit::TestAppContext) {
    struct Case {
        button: &'static str,
        expect_open: usize,
        expect_archive: bool,
    }
    let cases = [
        Case {
            button: "recovery-restore",
            expect_open: 1,
            expect_archive: false,
        },
        Case {
            button: "recovery-decline",
            expect_open: 0,
            expect_archive: false,
        },
    ];
    for case in cases {
        let directory = TestDirectory::new();
        let cache = seed_recovery_store(&directory, "recovery-click");
        let archive = cache.join("autosave").join("multi-doc.ptz");
        let file_io = Arc::new(
            LocalFileIo::new(directory.path(), directory.path().join("approvals.json"))
                .expect("file boundary opens"),
        );
        let (window, content) = mount_app(cx, None, Some(file_io));
        cx.update_window(window.into(), |_, window, cx| {
            content.update(cx, |app, cx| {
                app.use_autosave_cache_root_for_test(cache.clone());
                app.prepare_recovery_from(&cache, cx);
            });
            window.render_frame(cx);
            window.click(case.button, cx);
            window.render_frame(cx);
            content.update(cx, |app, cx| {
                let state = app.state_for_test().read(cx);
                assert_eq!(
                    state.active_dialog, None,
                    "{} answers the prompt",
                    case.button
                );
                assert_eq!(
                    app.open_tab_ids_for_test().len(),
                    case.expect_open,
                    "{} opens {} document(s)",
                    case.button,
                    case.expect_open
                );
                assert!(
                    state.status_error.is_none(),
                    "{} reports no failure: {:?}",
                    case.button,
                    state.status_error
                );
            });
        })
        .expect("test window remains open");
        assert_eq!(
            archive.is_file(),
            case.expect_archive,
            "{} leaves the archive present: {}",
            case.button,
            case.expect_archive
        );
    }
}

/// A launch that names a file on the command line while an autosave from a
/// different document sits in the cache: the named document is on screen and the
/// recovery offer is still up. This is the composite the startup order exists to
/// protect, driven through the production constructor with the cache root
/// injected, which is what `use_autosave_cache_root_for_test` could not do.
#[gpui_kit::test]
fn recovering_the_document_that_is_already_open_swaps_its_tab(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let source = directory.path().join("named.ptz");
    std::fs::write(&source, super::commands::multi_layer_archive_with(false))
        .expect("the named archive is written");
    let file_io = LocalFileIo::new(directory.path(), directory.path().join("approvals.json"))
        .expect("the file boundary opens");
    file_io
        .approve_path(&source)
        .expect("the named archive is approved");
    let io: Arc<dyn FileIo> = Arc::new(file_io);

    let cache = directory.path().join("same-doc-cache");
    let autosave = cache.join("autosave");
    std::fs::create_dir_all(&autosave).expect("the autosave directory");
    std::fs::write(
        autosave.join("multi-doc.ptz"),
        super::commands::multi_layer_archive_with(false),
    )
    .expect("the autosave of the same document is written");
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0);
    // The archive is stamped after the file on screen, so it can hold work the
    // user has not got in front of them and the offer has to stand.
    std::fs::write(
        autosave.join("manifest.json"),
        format!(r#"{{"multi-doc":"Unsaved edits|{}"}}"#, now_ms + 60_000),
    )
    .expect("the manifest is written");

    let (window, content) = mount_app_with_cache_root(cx, source, io, cache.clone());
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let (offered, tab_count) = {
            let app = content.read(cx);
            let state = app.state_for_test().read(cx);
            (
                state
                    .recovery_entries
                    .iter()
                    .map(|row| row.doc_id.clone())
                    .collect::<Vec<_>>(),
                state.tabs.len(),
            )
        };
        assert_eq!(
            offered,
            vec!["multi-doc".to_string()],
            "an autosave of the document on screen is still offered, because it can hold work \
             newer than the file"
        );
        assert_eq!(tab_count, 1, "the named document is one tab");

        content.update(cx, |app, cx| {
            app.restore_autosaves_from(&cache, cx);
            assert_eq!(
                app.active_document_id_for_test().as_deref(),
                Some("multi-doc"),
                "the recovered document is the one on screen"
            );
            let state = app.state_for_test().read(cx);
            assert_eq!(
                state.tabs.len(),
                1,
                "recovering the open document swaps its session instead of adding a second tab"
            );
            assert_eq!(
                state.active_dialog, None,
                "the recovery prompt closes once the archive is opened"
            );
            assert_eq!(
                state.status_error, None,
                "the swap succeeds, so recovery reports no failure"
            );
        });
    })
    .expect("test window remains open");

    let archive = directory
        .path()
        .join("same-doc-cache")
        .join("autosave")
        .join("multi-doc.ptz");
    assert!(
        !archive.exists(),
        "the restored archive leaves the store so the next start does not offer it again"
    );
}

#[gpui_kit::test]
fn explicit_open_and_startup_recovery_coexist_at_startup(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let source = directory.path().join("named.ptz");
    std::fs::write(&source, super::commands::multi_layer_archive_with(false))
        .expect("the named archive is written");
    let file_io = LocalFileIo::new(directory.path(), directory.path().join("approvals.json"))
        .expect("the file boundary opens");
    file_io
        .approve_path(&source)
        .expect("the named archive is approved");
    let io: Arc<dyn FileIo> = Arc::new(file_io);

    let cache = directory.path().join("startup-order-cache");
    let autosave = cache.join("autosave");
    std::fs::create_dir_all(&autosave).expect("the autosave directory");
    std::fs::write(
        autosave.join("other-doc.ptz"),
        super::commands::multi_layer_archive_with(false),
    )
    .expect("the stale autosave is written");
    // Startup runs the 7-day stale cleanup before it offers anything, so the
    // fixture is written with a current timestamp rather than a fixed one.
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0);
    std::fs::write(
        autosave.join("manifest.json"),
        format!(r#"{{"other-doc":"Other work|{now_ms}"}}"#),
    )
    .expect("the manifest is written");

    let (window, content) = mount_app_with_cache_root(cx, source, io, cache);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let app = content.read(cx);
        assert_eq!(
            app.active_document_id_for_test().as_deref(),
            Some("multi-doc"),
            "the document named on the command line is the one on screen"
        );
        let state = app.state_for_test().read(cx);
        let entries = state
            .recovery_entries
            .iter()
            .map(|row| row.doc_id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            entries,
            vec!["other-doc"],
            "the stale work is what is offered"
        );
        assert_eq!(
            state.active_dialog,
            Some(crate::state::DialogId::Recovery),
            "the recovery offer is still presented over the opened document"
        );
    })
    .expect("test window remains open");
}

/// The sweep records the archive only after the background write returns.
#[gpui_kit::test]
fn async_autosave_writes_the_archive_and_records_it(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let cache = directory.path().join("async-cache");
    std::fs::create_dir(&cache).expect("cache directory");
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            app.mark_active_document_dirty_for_test()
                .expect("the session is dirty");
            app.autosave_async(&cache, cx);
            assert!(app.autosave_in_flight, "the sweep owns the store");
        });
    })
    .expect("test window remains open");
    cx.run_until_parked();
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            assert!(!app.autosave_in_flight, "the sweep reports back");
            assert_eq!(
                app.state_for_test().read(cx).autosave_status,
                AutosaveStatus::Saved
            );
        });
    })
    .expect("test window remains open");

    let entries = AutosaveStore::new(&cache).list().expect("manifest reads");
    assert_eq!(entries.len(), 1, "the archive is recorded");
    assert!(
        cache
            .join("autosave")
            .join(format!("{}.ptz", entries[0].doc_id()))
            .is_file()
    );
}

/// A second call while one sweep runs is skipped.
#[gpui_kit::test]
fn autosave_async_skips_while_a_sweep_is_in_flight(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let cache = directory.path().join("busy-cache");
    std::fs::create_dir(&cache).expect("cache directory");
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            app.mark_active_document_dirty_for_test()
                .expect("the session is dirty");
            app.autosave_in_flight = true;
            app.autosave_async(&cache, cx);
            assert!(app.autosave_in_flight);
        });
    })
    .expect("test window remains open");
    cx.run_until_parked();
    assert!(
        !cache.join("autosave").exists(),
        "the skipped sweep writes nothing"
    );
}

/// Ctrl+S mid-flight must not leave a recovery entry.
#[gpui_kit::test]
fn a_save_while_autosave_is_in_flight_drops_the_archive(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let cache = directory.path().join("save-race-cache");
    std::fs::create_dir(&cache).expect("cache directory");
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            app.mark_active_document_dirty_for_test()
                .expect("the session is dirty");
            app.autosave_async(&cache, cx);
            app.save_document_action(&SaveDocument, cx);
        });
    })
    .expect("test window remains open");
    cx.run_until_parked();

    let store = AutosaveStore::new(&cache);
    assert!(
        store.list().expect("manifest reads").is_empty(),
        "the saved state has no recovery entry"
    );
    assert!(
        !cache
            .join("autosave")
            .join("bounded-raster-doc.ptz")
            .exists(),
        "the stale archive is removed"
    );
}

/// A saved revision newer than the capture invalidates the archive.
#[gpui_kit::test]
fn an_edit_and_save_past_the_captured_revision_drops_the_archive(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let cache = directory.path().join("revision-race-cache");
    std::fs::create_dir(&cache).expect("cache directory");
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            app.mark_active_document_dirty_for_test()
                .expect("the session is dirty");
            app.autosave_async(&cache, cx);
            app.mark_active_document_dirty_for_test()
                .expect("an edit while the archive writes");
            app.save_document_action(&SaveDocument, cx);
            app.mark_active_document_dirty_for_test()
                .expect("another edit keeps the session dirty");
        });
    })
    .expect("test window remains open");
    cx.run_until_parked();

    let store = AutosaveStore::new(&cache);
    assert!(
        store.list().expect("manifest reads").is_empty(),
        "a newer saved revision invalidates the archive"
    );
}

/// Edit 1 is captured, then Ctrl+S at the same revision and Edit 2 land: the
/// captured archive is stale and must not be recorded.
#[gpui_kit::test]
fn an_edit_save_edit_while_autosave_is_in_flight_drops_the_stale_archive(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let cache = directory.path().join("save-edit-race-cache");
    std::fs::create_dir(&cache).expect("cache directory");
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            app.mark_active_document_dirty_for_test().expect("edit 1");
            app.autosave_async(&cache, cx);
            app.save_document_action(&SaveDocument, cx);
            app.mark_active_document_dirty_for_test().expect("edit 2");
        });
    })
    .expect("test window remains open");
    cx.run_until_parked();

    assert!(
        AutosaveStore::new(&cache)
            .list()
            .expect("manifest reads")
            .is_empty(),
        "the stale Edit 1 archive is not recorded"
    );
    assert!(
        !cache
            .join("autosave")
            .join("bounded-raster-doc.ptz")
            .exists(),
        "the stale Edit 1 archive is removed"
    );
}

/// A document reopened under the same ID is a new session: the archive of the
/// old one must not be recorded against it.
#[gpui_kit::test]
fn a_reopened_session_is_not_the_captured_one(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, source) = mount_fixture_app(cx, &directory);
    let cache = directory.path().join("reopen-cache");
    std::fs::create_dir(&cache).expect("cache directory");
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            app.mark_active_document_dirty_for_test().expect("edit 1");
            app.autosave_async(&cache, cx);
            let doc_id = app
                .active_document_id_for_test()
                .expect("a document is open");
            app.sessions
                .discard(&doc_id)
                .expect("the old session closes");
            let file_io = app.ensure_file_io().expect("the file boundary is open");
            let loaded =
                crate::services::document::load_document_candidate(file_io.as_ref(), &source)
                    .expect("the document reloads");
            app.sessions
                .open(loaded, "Fixture", Some(source.clone()))
                .expect("the document reopens");
            app.sessions
                .mark_dirty(&doc_id)
                .expect("the reopened session is dirty");
        });
    })
    .expect("test window remains open");
    cx.run_until_parked();

    assert!(
        AutosaveStore::new(&cache)
            .list()
            .expect("manifest reads")
            .is_empty(),
        "the old session's archive is not recorded against the reopened one"
    );
}

/// The quit flush retries while a background write holds the archive target.
#[gpui_kit::test]
fn the_quit_flush_waits_for_an_in_flight_archive_target(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let cache = directory.path().join("quit-cache");
    let autosave_dir = cache.join("autosave");
    std::fs::create_dir_all(&autosave_dir).expect("autosave directory");
    let files = LocalFileIo::new(directory.path(), directory.path().join("approvals.json"))
        .expect("file boundary opens");
    let target = files
        .authorize_save_target(&autosave_dir.join("bounded-raster-doc.ptz"))
        .expect("the archive target is authorized");
    let handle = crate::services::save_stream::SaveStream
        .begin(target, b"{}")
        .expect("a writer holds the target");
    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(200));
        crate::services::save_stream::SaveStream
            .end(handle)
            .expect("the holding writer releases the target");
    });
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, _cx| {
            app.mark_active_document_dirty_for_test()
                .expect("the session is dirty");
            app.flush_autosaves_for_quit(&cache);
        });
    })
    .expect("test window remains open");
    release.join().expect("the holding writer finishes");

    assert_eq!(
        AutosaveStore::new(&cache)
            .list()
            .expect("manifest reads")
            .len(),
        1,
        "the latest revision is archived after the target is released"
    );
}

/// A closed session leaves no recovery entry.
#[gpui_kit::test]
fn a_close_while_autosave_is_in_flight_drops_the_archive(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let cache = directory.path().join("close-race-cache");
    std::fs::create_dir(&cache).expect("cache directory");
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            app.mark_active_document_dirty_for_test()
                .expect("the session is dirty");
            app.autosave_async(&cache, cx);
            let doc_id = app
                .active_document_id_for_test()
                .expect("a document is open");
            app.sessions.discard(&doc_id).expect("the session closes");
        });
    })
    .expect("test window remains open");
    cx.run_until_parked();

    assert!(
        AutosaveStore::new(&cache)
            .list()
            .expect("manifest reads")
            .is_empty(),
        "a closed session is not offered for recovery"
    );
}

/// The interval persists and reaches the settings snapshot.
#[gpui_kit::test]
fn the_autosave_interval_round_trips_through_settings(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let settings_path = directory.path().join("settings.json");
    let settings = FileSettings::at(settings_path.clone());
    let (window, content) = mount_settings_app(cx, settings, &directory);
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            app.set_autosave_interval(180, cx);
            assert_eq!(app.autosave_interval_secs, 180);
            assert_eq!(app.performance_snapshot().autosave_interval_secs, 180);
            app.set_autosave_interval(0, cx);
            assert_eq!(app.autosave_interval_secs, 0);
        });
    })
    .expect("test window remains open");

    let reloaded = FileSettings::at(settings_path);
    assert_eq!(reloaded.read(INTERVAL_KEY).as_deref(), Some("0"));
    assert_eq!(autosave_interval_secs(Some("180")), 180);
    assert_eq!(autosave_interval_secs(Some("junk")), 60);
}

/// Unused archives go; open dirty recovery and cache budgets stay.
#[gpui_kit::test]
fn clear_cache_keeps_open_dirty_recovery_and_drops_unused_archives(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let cache = directory.path().join("clear-cache");
    let autosave_dir = cache.join("autosave");
    std::fs::create_dir_all(&autosave_dir).expect("autosave directory");
    let store = AutosaveStore::new(&cache);
    store
        .record_manifest_entry("stale-doc", "Stale", 1)
        .expect("stale entry is recorded");
    std::fs::write(autosave_dir.join("stale-doc.ptz"), b"stale").expect("stale archive");
    std::fs::write(autosave_dir.join("orphan.ptz"), b"orphan").expect("orphan archive");
    std::fs::write(autosave_dir.join("manifest.json.tmp-1-1"), b"temp").expect("orphan temp");

    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            app.use_autosave_cache_root_for_test(cache.clone());
            app.mark_active_document_dirty_for_test()
                .expect("the session is dirty");
            app.autosave_dirty_sessions(&cache)
                .expect("the dirty recovery is written");
            let _ = app
                .viewport_cache
                .layer("doc", "layer", 0, 1, 1, || Some(vec![7; 4]));
            assert!(app.viewport_cache.bytes() > 0);
            app.clear_caches(cx);
            assert_eq!(app.viewport_cache.bytes(), 0, "buffers are dropped");
            assert!(app.projection_cache.is_none());
            assert_eq!(app.gpu_viewport.cache_bytes(), 0);
        });
    })
    .expect("test window remains open");

    assert!(
        autosave_dir.join("bounded-raster-doc.ptz").is_file(),
        "open dirty recovery is protected"
    );
    assert!(!autosave_dir.join("stale-doc.ptz").exists());
    assert!(!autosave_dir.join("orphan.ptz").exists());
    assert!(!autosave_dir.join("manifest.json.tmp-1-1").exists());
    let remaining = store.list().expect("manifest reads");
    assert_eq!(
        remaining
            .iter()
            .map(|entry| entry.doc_id())
            .collect::<Vec<_>>(),
        vec!["bounded-raster-doc"]
    );
}

#[gpui_kit::test]
fn each_autosave_state_paints_its_status_dot(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        for status in [
            crate::state::AutosaveStatus::Saving,
            crate::state::AutosaveStatus::Saved,
            crate::state::AutosaveStatus::Error,
        ] {
            content.update(cx, |app, cx| {
                app.state_for_test()
                    .update(cx, |state, _| state.autosave_status = status);
            });
            window.render_frame(cx);
            let bounds = window.find("autosave-dot").bounds();
            let width: f32 = bounds.size.width.into();
            let height: f32 = bounds.size.height.into();
            assert!(
                (width - 8.0).abs() < 0.6 && (height - 8.0).abs() < 0.6,
                "the {status:?} cell carries the design's 8px dot, got {width}x{height}"
            );
        }
    })
    .expect("test window remains open");
}
