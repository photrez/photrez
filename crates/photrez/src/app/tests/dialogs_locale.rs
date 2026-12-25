// Shell dialogs and the locale they render in: the Settings dialog and its locale switch,
// the startup locale from the stored preference, the About dialog, the resize prompt, and
// Escape plus titlebar-close across them, with the latency legs that measure the same paths.
// They share no fixture with the document-tab tests above, which is why they are a module.
use super::*;
use gpui_kit::test::TestWindowExt as _;

fn language_option(locale: crate::i18n::Locale) -> String {
    let index = crate::i18n::locales()
        .iter()
        .position(|candidate| *candidate == locale)
        .expect("locale is available");
    format!("settings-language-option-{index}")
}

#[gpui_kit::test]
fn settings_dialog_switches_the_locale(cx: &mut gpui_kit::TestAppContext) {
    use crate::i18n::{self, Locale};

    struct RestoreLocale;
    impl Drop for RestoreLocale {
        fn drop(&mut self) {
            i18n::set_locale(Locale::En);
        }
    }

    let _guard = crate::i18n::TEST_LOCALE_LOCK
        .lock()
        .expect("locale lock is not poisoned");
    i18n::set_locale(Locale::En);
    let _restore = RestoreLocale;
    let id_option = language_option(Locale::Id);

    let directory = TestDirectory::new();
    let settings =
        crate::services::settings::FileSettings::at(directory.path().join("settings.json"));
    let (window, content) = mount_settings_app(cx, settings.clone(), &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.active_dialog = Some(crate::state::DialogId::Settings);
            });
        });
        window.render_frame(cx);
        window.click("settings-language", cx);
        window.render_frame(cx);
        window.click(id_option.clone(), cx);
        window.render_frame(cx);
        assert_eq!(
            settings.read(crate::i18n::LOCALE_KEY).as_deref(),
            Some("id")
        );
        content.update(cx, |app, cx| {
            app.set_locale(Locale::En, cx);
        });
        assert_eq!(
            settings.read(crate::i18n::LOCALE_KEY).as_deref(),
            Some("en")
        );
    })
    .expect("test window remains open");
}

/// A test mount must not reset the process-wide locale: the harness mounts
/// many apps in parallel, and the locale tests own that global behind the
/// shared lock.
#[gpui_kit::test]
fn mounting_an_app_does_not_reset_the_process_locale(cx: &mut gpui_kit::TestAppContext) {
    use crate::i18n::{self, Locale};

    struct RestoreLocale;
    impl Drop for RestoreLocale {
        fn drop(&mut self) {
            i18n::set_locale(Locale::En);
        }
    }

    let _guard = crate::i18n::TEST_LOCALE_LOCK
        .lock()
        .expect("locale lock is not poisoned");
    i18n::set_locale(Locale::Id);
    let _restore = RestoreLocale;

    let directory = TestDirectory::new();
    let settings =
        crate::services::settings::FileSettings::at(directory.path().join("settings.json"));
    let (_window, _content) = mount_settings_app(cx, settings, &directory);
    assert_eq!(
        i18n::locale(),
        Locale::Id,
        "the mount leaves the process locale alone"
    );
}

/// The stored `photrez.locale` preference decides the startup locale.
/// The app resolves it while it is constructed, so the first frame already
/// renders the translated shell with no interaction.
#[gpui_kit::test]
fn startup_locale_comes_from_the_stored_preference(cx: &mut gpui_kit::TestAppContext) {
    use crate::i18n::{self, Locale};

    struct RestoreLocale;
    impl Drop for RestoreLocale {
        fn drop(&mut self) {
            i18n::set_locale(Locale::En);
        }
    }

    let _guard = crate::i18n::TEST_LOCALE_LOCK
        .lock()
        .expect("locale lock is not poisoned");
    i18n::set_locale(Locale::En);
    let _restore = RestoreLocale;

    let directory = TestDirectory::new();
    let settings =
        crate::services::settings::FileSettings::at(directory.path().join("settings.json"));
    settings.write(i18n::LOCALE_KEY, Locale::Id.code());
    let (window, content) = mount_settings_app(cx, settings.clone(), &directory);
    cx.update_window(window.into(), |_, window, cx| {
        assert_eq!(
            content.read(cx).startup_locale(),
            Locale::Id,
            "the app resolves the stored preference at startup"
        );
        window.render_frame(cx);
        content.update(cx, |app, cx| app.set_locale(Locale::En, cx));
    })
    .expect("test window remains open");
    assert_eq!(
        settings.read(i18n::LOCALE_KEY).as_deref(),
        Some("en"),
        "the same store the startup read from receives the later choice"
    );
}

/// The Settings dialog opens through the Settings menu and
/// closes with its primary OK button; the language dropdown floats over the
/// dialog and choosing an option switches the locale in place.
#[gpui_kit::test]
fn settings_dialog_opens_from_the_menu_and_ok_closes_it(cx: &mut gpui_kit::TestAppContext) {
    use crate::i18n::{self, Locale};

    struct RestoreLocale;
    impl Drop for RestoreLocale {
        fn drop(&mut self) {
            i18n::set_locale(Locale::En);
        }
    }

    let _guard = crate::i18n::TEST_LOCALE_LOCK
        .lock()
        .expect("locale lock is not poisoned");
    i18n::set_locale(Locale::En);
    let _restore = RestoreLocale;
    let id_option = language_option(Locale::Id);

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.open_menu = Some(crate::state::MenuId::Settings);
            });
        });
        window.render_frame(cx);
        window.click("menu-preferences", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            Some(crate::state::DialogId::Settings)
        );
        window.click("settings-language", cx);
        window.render_frame(cx);
        assert!(
            content.read(cx).state_for_test().read(cx).open_select == Some("settings-language"),
            "the language dropdown opens"
        );
        window.click(id_option.clone(), cx);
        window.render_frame(cx);
        assert_eq!(i18n::locale(), Locale::Id, "the floating option lands");
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .open_select
                .is_none(),
            "choosing closes the dropdown"
        );
        window.click("settings-ok", cx);
        window.render_frame(cx);
        let state = content.read(cx).state_for_test().read(cx);
        assert_eq!(state.active_dialog, None, "OK closes the dialog");
    })
    .expect("test window remains open");
}

/// The titlebar close is a real 20 px button, not decoration. It
/// dismisses Settings the same way OK does, and it is hit-testable for hover.
#[gpui_kit::test]
fn settings_titlebar_close_dismisses_the_dialog(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.open_menu = Some(crate::state::MenuId::Settings);
            });
        });
        window.render_frame(cx);
        window.click("menu-preferences", cx);
        window.render_frame(cx);
        window.hover("dialog-close", cx);
        window.click("dialog-close", cx);
        window.render_frame(cx);
        let state = content.read(cx).state_for_test().read(cx);
        assert_eq!(
            state.active_dialog, None,
            "the titlebar close dismisses the dialog"
        );
        assert!(state.open_select.is_none(), "closing resets the dropdown");
    })
    .expect("test window remains open");
}

/// Escape routes to the dismissal handler for a managed-focus
/// dialog. Settings and About have no field of their own, so the chrome's
/// focus target owns the key.
#[gpui_kit::test]
fn escape_dismisses_settings_and_about(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.open_menu = Some(crate::state::MenuId::Settings);
            });
        });
        window.render_frame(cx);
        window.click("menu-preferences", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            Some(crate::state::DialogId::Settings)
        );
        window.press("escape", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            None,
            "Escape closes Settings"
        );

        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.open_menu = Some(crate::state::MenuId::Help);
            });
        });
        window.render_frame(cx);
        window.click("menu-about", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            Some(crate::state::DialogId::About)
        );
        window.press("escape", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            None,
            "Escape closes About"
        );
    })
    .expect("test window remains open");
}

/// Escape reaches Export and Print, closing an open Print dropdown first.
#[gpui_kit::test]
fn escape_dismisses_export_and_print_and_print_close_clears_its_dropdown(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        let open_file_row = |window: &mut gpui_kit::Window,
                             content: &Entity<App>,
                             row: &'static str,
                             cx: &mut gpui_kit::App| {
            content.update(cx, |app, cx| {
                app.state_for_test().update(cx, |state, _| {
                    state.open_menu = Some(crate::state::MenuId::File);
                });
                cx.notify();
            });
            window.render_frame(cx);
            window.click(row, cx);
            window.render_frame(cx);
        };

        open_file_row(window, &content, "menu-file-export", cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            Some(crate::state::DialogId::Export)
        );
        window.press("escape", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            None,
            "Escape closes Export"
        );

        open_file_row(window, &content, "menu-file-print", cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            Some(crate::state::DialogId::Print)
        );
        window.click("print-unit", cx);
        window.render_frame(cx);
        assert!(
            content.read(cx).state_for_test().read(cx).print.unit_open,
            "the unit list opens"
        );
        window.press("escape", cx);
        window.render_frame(cx);
        {
            let state = content.read(cx).state_for_test().read(cx);
            assert!(!state.print.unit_open, "the first Escape closes the list");
            assert_eq!(
                state.active_dialog,
                Some(crate::state::DialogId::Print),
                "the dialog stays"
            );
        }
        window.press("escape", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            None,
            "the second Escape closes Print"
        );

        open_file_row(window, &content, "menu-file-print", cx);
        window.click("print-unit", cx);
        window.render_frame(cx);
        window.click("dialog-close", cx);
        window.render_frame(cx);
        let state = content.read(cx).state_for_test().read(cx);
        assert_eq!(
            state.active_dialog, None,
            "the close button dismisses Print"
        );
        assert!(
            !state.print.unit_open,
            "the close button clears the open dropdown"
        );
    })
    .expect("test window remains open");
}

/// The About dialog mounts through the Help menu with its two link
/// buttons and the crate version, and its footer/inline close both dismiss it.
#[gpui_kit::test]
fn about_dialog_mounts_its_links_and_closes(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.open_menu = Some(crate::state::MenuId::Help);
            });
        });
        window.render_frame(cx);
        window.click("menu-about", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            Some(crate::state::DialogId::About)
        );
        window.find("dialog-about");
        // The pill's accessible name is the string the view renders, so this
        // proves the About surface shows the crate version. The helper alone
        // cannot: it returns the same macro the assertion compares against, so
        // a version that never reaches the screen would still satisfy it.
        assert_eq!(
            window.find("about-version").label(),
            Some(concat!("v", env!("CARGO_PKG_VERSION"))),
            "the About surface mounts the crate version, not a copy of it"
        );
        window.find("about-close");
        window.click("about-close", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            None,
            "the About footer closes the dialog"
        );

        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.open_menu = Some(crate::state::MenuId::Help);
            });
        });
        window.render_frame(cx);
        window.click("menu-about", cx);
        window.render_frame(cx);
        window.click("dialog-close", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            None,
            "the About titlebar X closes the dialog"
        );
    })
    .expect("test window remains open");
}

/// Each dialog supplies its own dismissal, so the close X on Resize
/// Cancel-paths (no pending resize session survives).
#[gpui_kit::test]
fn resize_titlebar_close_cancels_the_pending_session(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.open_menu = Some(crate::state::MenuId::Image);
            });
        });
        window.render_frame(cx);
        window.click("menu-resize-canvas", cx);
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .resize_canvas
                .is_some()
        );
        window.click("dialog-close", cx);
        window.render_frame(cx);
        let state = content.read(cx).state_for_test().read(cx);
        assert_eq!(state.active_dialog, None, "the close X closes Resize");
        assert!(
            state.resize_canvas.is_none(),
            "the pending resize session is dropped, not applied"
        );
    })
    .expect("test window remains open");
}

/// Dragging the title bar moves the dialog only while the pointer button is
/// held. Releasing over the panel ends the drag, and a later hover move does
/// not move it again.
#[gpui_kit::test]
fn dialog_drag_follows_only_while_button_is_held(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.active_dialog = Some(crate::state::DialogId::About);
            });
        });
        window.render_frame(cx);
        let handle = window.find("dialog-drag-handle").bounds().center();
        let dialog_at =
            |window: &mut gpui_kit::Window| window.find("dialog-surface").bounds().origin;
        let start_dialog = dialog_at(window);
        let end_handle =
            gpui_kit::point(handle.x + gpui_kit::px(40.0), handle.y + gpui_kit::px(20.0));
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: handle,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: end_handle,
                pressed_button: Some(gpui_kit::MouseButton::Left),
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let moved_dialog = dialog_at(window);
        assert!(
            (moved_dialog.x - start_dialog.x - gpui_kit::px(40.0)).abs() < gpui_kit::px(1.0)
                && (moved_dialog.y - start_dialog.y - gpui_kit::px(20.0)).abs() < gpui_kit::px(1.0),
            "holding the left button moves the dialog by the pointer delta"
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: end_handle,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let stopped_dialog = dialog_at(window);
        let hover_position = gpui_kit::point(
            end_handle.x + gpui_kit::px(40.0),
            end_handle.y + gpui_kit::px(40.0),
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: hover_position,
                pressed_button: None,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert_eq!(
            dialog_at(window),
            stopped_dialog,
            "releasing the button ends the drag even over the panel"
        );
        assert_eq!(stopped_dialog, moved_dialog);
    })
    .expect("test window remains open");
}

/// On a wide window the horizontal drag range follows the width, not the
/// shorter edge, so the dialog can be pulled sideways past the old limit.
#[gpui_kit::test]
fn dialog_drag_uses_the_window_width_for_horizontal_room(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.active_dialog = Some(crate::state::DialogId::About);
            });
        });
        window.render_frame(cx);
        let handle = window.find("dialog-drag-handle").bounds().center();
        let dialog_at =
            |window: &mut gpui_kit::Window| window.find("dialog-surface").bounds().origin;
        let start_dialog = dialog_at(window);
        let end_handle = gpui_kit::point(
            handle.x + gpui_kit::px(400.0),
            handle.y + gpui_kit::px(20.0),
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: handle,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: end_handle,
                pressed_button: Some(gpui_kit::MouseButton::Left),
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let moved_dialog = dialog_at(window);
        assert!(
            (moved_dialog.x - start_dialog.x - gpui_kit::px(400.0)).abs() < gpui_kit::px(1.0),
            "a 400px sideways drag moves the dialog the full 400px"
        );
    })
    .expect("test window remains open");
}

/// The Performance controls persist each choice and apply it live: the
/// renderer switch, the memory cap, and the history depth.
#[gpui_kit::test]
fn performance_settings_persist_and_apply(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let settings =
        crate::services::settings::FileSettings::at(directory.path().join("settings.json"));
    let (window, content) = mount_settings_app(cx, settings.clone(), &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.active_dialog = Some(crate::state::DialogId::Settings);
            });
        });
        window.render_frame(cx);

        window.click("settings-gpu", cx);
        window.render_frame(cx);
        window.click("settings-gpu-option-1", cx);
        window.render_frame(cx);
        assert_eq!(
            settings.read(photrez_gpu::SETTINGS_KEY).as_deref(),
            Some("cpu"),
            "CPU Only is stored"
        );

        window.click("settings-memory", cx);
        window.render_frame(cx);
        window.click("settings-memory-option-2", cx);
        window.render_frame(cx);
        assert_eq!(
            settings.read(crate::services::memory::LIMIT_KEY).as_deref(),
            Some("2048"),
            "2 GiB is stored as MiB"
        );

        window.click("settings-history", cx);
        window.render_frame(cx);
        window.click("settings-history-option-2", cx);
        window.render_frame(cx);
        assert_eq!(
            settings
                .read(crate::services::memory::HISTORY_KEY)
                .as_deref(),
            Some("100"),
            "100 history states is stored"
        );
        assert_eq!(content.read(cx).history_states, 100);
        assert_eq!(content.read(cx).memory_limit_mb, Some(2048));

        window.click("settings-autosave", cx);
        window.render_frame(cx);
        window.click("settings-autosave-option-2", cx);
        window.render_frame(cx);
        assert_eq!(
            settings
                .read(crate::services::autosave::INTERVAL_KEY)
                .as_deref(),
            Some("180"),
            "3 minutes is stored as seconds"
        );
        assert_eq!(content.read(cx).autosave_interval_secs, 180);

        content.update(cx, |app, _| {
            app.use_autosave_cache_root_for_test(directory.path().join("cache"));
        });
        window.click("settings-clear-cache", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).viewport_cache.bytes(),
            0,
            "the button reaches the cache sweep"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn expanded_hit_targets_meet_24px_without_overlapping_siblings(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("new-document", cx);
        window.render_frame(cx);
        window.click("new-doc-create", cx);
        window.render_frame(cx);

        let tabs = content.read(cx).state_for_test().read(cx).tabs.clone();
        assert!(tabs.len() >= 2, "two document tabs mounted");
        let first_tab = window
            .find(format!("document-tab-{}", tabs[0].doc_id))
            .bounds();
        let first_close = window
            .find(format!("close-tab-{}", tabs[0].doc_id))
            .bounds();
        let second_tab = window
            .find(format!("document-tab-{}", tabs[1].doc_id))
            .bounds();
        assert!(f32::from(first_close.size.width) >= 24.0);
        assert!(f32::from(first_close.size.height) >= 24.0);
        assert!(first_close.right() <= first_tab.right());
        assert!(first_close.top() >= first_tab.top());
        assert!(first_close.bottom() <= first_tab.bottom());
        assert!(first_tab.right() <= second_tab.left());

        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.active_dialog = Some(crate::state::DialogId::Export);
                state.export_format = crate::state::ExportFormat::Jpeg;
            });
            cx.notify();
        });
        window.render_frame(cx);
        let export_trigger = window.find("export-format-trigger").bounds();
        let export_slider = window.find("export-quality").bounds();
        let export_confirm = window.find("export-confirm").bounds();
        assert!(f32::from(export_slider.size.height) >= 24.0);
        assert!(export_trigger.bottom() <= export_slider.top());
        assert!(export_slider.bottom() <= export_confirm.top());

        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.active_dialog = Some(crate::state::DialogId::Print);
            });
            cx.notify();
        });
        window.render_frame(cx);
        let paper_white = window.find("print-paper-white").bounds();
        let print_cancel = window.find("print-cancel").bounds();
        assert!(f32::from(paper_white.size.height) >= 24.0);
        assert!(paper_white.right() <= print_cancel.left());
    })
    .expect("test window remains open");
}
