use super::*;
use gpui_kit::test::TestWindowExt as _;

/// A control's frame as four floats, so a failure message can say where the
/// element actually was when the click missed it.
fn row_frame(window: &mut gpui_kit::Window, id: &'static str) -> [f32; 4] {
    let bounds = window.find(id).bounds();
    [
        f32::from(bounds.origin.x),
        f32::from(bounds.origin.y),
        f32::from(bounds.size.width),
        f32::from(bounds.size.height),
    ]
}

/// Open the Print dialog with a pinned printer list. `print_document_action`
/// enumerates this machine's spooler, and a host with no printers gets the
/// warning row in place of the picker, so the inspector's contents would depend
/// on where the test runs. The perf tests keep the real enumeration: it is what
/// they measure.
pub(super) fn open_print_dialog(
    content: &Entity<App>,
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
) {
    content.update(cx, |app, cx| {
        app.print_document_action(&crate::app::PrintDocument, cx);
        app.state_for_test().update(cx, |state, _| {
            state.print.printers = vec!["First printer".to_string(), "Second printer".to_string()];
            state.print.error = None;
            state.print.printer = 0;
        });
    });
    window.render_frame(cx);
    assert!(
        window.try_find("print-error").is_none(),
        "a listed printer keeps the warning row out of the inspector"
    );
}

#[gpui_kit::test]
#[gpui_kit::test]
fn print_cancel_with_paper_list_open_starts_closed_on_reopen(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        open_print_dialog(&content, window, cx);
        window.click("print-paper", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("print-paper-option-1").is_some(),
            "the paper list opens"
        );
        assert!(
            content.read(cx).state_for_test().read(cx).print.paper_open,
            "the paper flag must be open before dismiss"
        );
        window.click("print-cancel", cx);
        window.render_frame(cx);
        open_print_dialog(&content, window, cx);
        let state = content.read(cx).state_for_test().read(cx);
        assert!(!state.print.paper_open);
        assert!(
            window.try_find("print-paper-option-1").is_none(),
            "reopened Print must not show the previous paper list"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn opening_print_dialog_reports_printer_enumeration_failure(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.open_print_dialog_with_printers(
                Err(crate::services::print::PrintError::UnsupportedPlatform),
                cx,
            );
        });
        window.render_frame(cx);
        {
            let state = content.read(cx).state_for_test().read(cx);
            assert_eq!(state.active_dialog, Some(crate::state::DialogId::Print));
            assert!(state.print.error.is_some());
        }
        assert!(window.try_find("print-error").is_some());
        content.update(cx, |app, cx| {
            app.open_print_dialog_with_printers(Ok(Vec::new()), cx);
        });
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .print
                .error
                .is_none(),
            "a successful enumeration clears the prior failure"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn print_dialog_controls_paper_orientation_and_copies(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        open_print_dialog(&content, window, cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            Some(crate::state::DialogId::Print)
        );
        // The paper list floats under its select, like the dialog's.
        window.click("print-paper", cx);
        window.render_frame(cx);
        window.click("print-paper-option-1", cx);
        window.render_frame(cx);
        window.click("print-orientation-landscape", cx);
        window.render_frame(cx);
        window.click("print-copies", cx);
        window.render_frame(cx);
        window.press("3", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        window.click("print-unit", cx);
        window.render_frame(cx);
        window.click("print-unit-option-1", cx);
        window.render_frame(cx);
        window.click("print-center", cx);
        window.render_frame(cx);
        window.click("print-scale-fit", cx);
        window.render_frame(cx);
        window.click("print-paper-white", cx);
        window.render_frame(cx);
        {
            let state = content.read(cx).state_for_test().read(cx);
            assert_eq!(state.print.paper, 1);
            assert!(state.print.landscape);
            assert_eq!(state.print.copies, 3, "typing 3 commits three copies");
            assert_eq!(state.print.unit, "cm");
            // This test failed once under full parallel load with no clue about why.
            // The row's own frame travels with the message so the next occurrence says
            // whether the click landed where the row actually was.
            assert!(
                !state.print.center_on_page,
                "Center on Page toggles; row frame {:?}",
                row_frame(window, "print-center")
            );
            assert!(
                !state.print.scale_to_fit,
                "Scale to Fit toggles; row frame {:?}",
                row_frame(window, "print-scale-fit")
            );
            assert!(
                !state.print.show_paper_white,
                "Show Paper White toggles; row frame {:?}",
                row_frame(window, "print-paper-white")
            );
        }
        window.click("print-cancel", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            None
        );
    })
    .expect("test window remains open");
}

/// The Print dialog's Scale track writes the percentage (10..=400) and drops
/// Scale to Fit, matching the dialog's range input (min 10, max 400).
#[gpui_kit::test]
fn print_scale_track_writes_the_percentage(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        open_print_dialog(&content, window, cx);
        let bounds = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .bounds
            .print_scale_slider
            .get()
            .expect("the Scale track is laid out");
        let x = bounds.origin.x + gpui_kit::px(f32::from(bounds.size.width) * 0.5);
        let moved_x = bounds.origin.x + gpui_kit::px(f32::from(bounds.size.width) * 0.75);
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
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: gpui_kit::point(moved_x, y),
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: gpui_kit::point(moved_x, y),
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let state = content.read(cx).state_for_test();
        let scale = state.read(cx).print.scale_percent;
        assert!(
            (295..=310).contains(&scale),
            "a captured move to three quarters into the track is about 303 %, got {scale}"
        );
        assert!(
            !state.read(cx).print.scale_to_fit,
            "dragging the Scale track clears Scale to Fit"
        );
    })
    .expect("test window remains open");
}

/// The Scale track takes a click as a focus, and from there the keyboard covers
/// the same 10..=400 range the pointer path maps, clearing Scale to Fit.
#[gpui_kit::test]
fn the_print_scale_track_answers_arrow_keys(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        open_print_dialog(&content, window, cx);

        let bounds = window.find("print-scale-track").bounds();
        window.click_at(
            "print-scale-track",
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
            .print
            .scale_percent;
        assert!(
            (195..=215).contains(&centre),
            "the click that focuses the track maps to about 205 %, got {centre}"
        );

        window.press("right", cx);
        window.press("up", cx);
        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .print
                .scale_percent,
            centre + 2,
            "arrows step the scale up one percent each"
        );
        window.press("home", cx);
        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .print
                .scale_percent,
            10,
            "Home reaches the track's 10 % floor"
        );
        window.press("end", cx);
        let state = content.read(cx).state_for_test();
        assert_eq!(
            state.read(cx).print.scale_percent,
            400,
            "End reaches the track's 400 % ceiling"
        );
        assert!(
            !state.read(cx).print.scale_to_fit,
            "keyboard steps leave Fit cleared, as a drag does"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn the_printer_properties_button_carries_the_catalog_copy(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        open_print_dialog(&content, window, cx);
        // Measured on this mount: 135 px for the catalog copy alone, 154 px once an
        // extra ellipsis is appended to it. The copy ends in an ellipsis in both
        // catalogs, so the wider button is the suffix coming back.
        let frame = row_frame(window, "print-settings");
        assert!(
            frame[2] <= 140.,
            "the printer-properties button is {} px wide, so its label carries more than the \
             catalog copy; row frame {:?}",
            frame[2],
            frame
        );
    })
    .expect("test window remains open");
}

/// Reads the open number session, if a field has one.
fn num_session(content: &Entity<App>, cx: &gpui_kit::App) -> Option<crate::state::NumFieldSession> {
    content.read(cx).state_for_test().read(cx).num_field.clone()
}

/// Closing Print while a numeric field owns the keyboard must drop the block.
#[gpui_kit::test]
fn closing_print_with_an_open_copies_field_keeps_zoom_shortcuts(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        let zoom_works =
            |window: &mut gpui_kit::Window, content: &Entity<App>, cx: &mut gpui_kit::App| {
                let before = content
                    .read(cx)
                    .camera_for_test()
                    .map(|camera| camera.zoom)
                    .unwrap_or(0.0);
                window.press("ctrl-=", cx);
                window.render_frame(cx);
                let zoomed = content
                    .read(cx)
                    .camera_for_test()
                    .map(|camera| camera.zoom)
                    .unwrap_or(0.0);
                assert!(zoomed > before, "Ctrl+= still zooms, {before} -> {zoomed}");
                window.press("ctrl-0", cx);
                window.render_frame(cx);
            };
        let open_copies =
            |window: &mut gpui_kit::Window, content: &Entity<App>, cx: &mut gpui_kit::App| {
                open_print_dialog(content, window, cx);
                window.click("print-copies", cx);
                window.render_frame(cx);
                assert!(
                    num_session(content, cx).is_some(),
                    "the copies field is open"
                );
            };

        // Escape: the first press cancels the field, the second closes Print.
        open_copies(window, &content, cx);
        window.press("escape", cx);
        window.press("escape", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            None
        );
        assert!(num_session(&content, cx).is_none());
        zoom_works(window, &content, cx);

        // Cancel.
        open_copies(window, &content, cx);
        window.click("print-cancel", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            None
        );
        assert!(num_session(&content, cx).is_none());
        zoom_works(window, &content, cx);

        // The titlebar close.
        open_copies(window, &content, cx);
        window.click("dialog-close", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            None
        );
        assert!(num_session(&content, cx).is_none());
        zoom_works(window, &content, cx);
    })
    .expect("test window remains open");
}

/// The copies row takes a typed count. The `- 1 +` stepper it replaces is
/// gone, and the row keeps the dialog's 1..=99 clamp.
#[gpui_kit::test]
fn the_copies_row_is_a_typed_field_not_a_stepper(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        open_print_dialog(&content, window, cx);
        assert!(
            window.try_find("print-copies").is_some(),
            "the copies row is one editable field"
        );
        assert!(
            window.try_find("print-copies-dec").is_none(),
            "the minus stepper button is gone"
        );
        assert!(
            window.try_find("print-copies-inc").is_none(),
            "the plus stepper button is gone"
        );

        window.click("print-copies", cx);
        window.render_frame(cx);
        let opened = num_session(&content, cx).expect("the copies field opens an edit session");
        assert_eq!(
            (opened.id, opened.edit.as_str()),
            ("print-copies", "1"),
            "the field seeds the dialog's own copy count"
        );
        for key in ["1", "2"] {
            window.press(key, cx);
        }
        window.press("enter", cx);
        window.render_frame(cx);
        let typed = content.read(cx).state_for_test().read(cx).print.copies;
        assert_eq!(typed, 12, "typing 12 commits twelve copies");

        // Over the ceiling: the field clamps to 99 rather than accepting 999.
        window.click("print-copies", cx);
        for key in ["9", "9", "9"] {
            window.press(key, cx);
        }
        window.press("enter", cx);
        window.render_frame(cx);
        let ceiling = content.read(cx).state_for_test().read(cx).print.copies;
        assert_eq!(ceiling, 99, "the typed count keeps the 99-copy ceiling");

        // Under the floor: a zero commits one copy, not zero.
        window.click("print-copies", cx);
        window.press("0", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        let floor = content.read(cx).state_for_test().read(cx).print.copies;
        assert_eq!(floor, 1, "the typed count keeps the 1-copy floor");
    })
    .expect("test window remains open");
}

/// Each orientation button draws a page shape inside it, in that button's
/// own aspect, and clicking it still drives the orientation.
#[gpui_kit::test]
fn the_orientation_buttons_draw_a_page_shape(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        open_print_dialog(&content, window, cx);
        assert!(
            window.try_find("print-portrait-glyph").is_some(),
            "the Portrait button draws a page, not only its label"
        );
        assert!(
            window.try_find("print-landscape-glyph").is_some(),
            "the Landscape button draws a page, not only its label"
        );
        let portrait = row_frame(window, "print-portrait-glyph");
        let landscape = row_frame(window, "print-landscape-glyph");
        assert!(
            portrait[2] > 0.0 && portrait[3] > 0.0,
            "the portrait button paints a page, not only text; frame {portrait:?}"
        );
        assert!(
            portrait[3] > portrait[2],
            "the portrait page is taller than it is wide; frame {portrait:?}"
        );
        assert!(
            landscape[2] > landscape[3],
            "the landscape page is wider than it is tall; frame {landscape:?}"
        );

        window.click("print-orientation-landscape", cx);
        window.render_frame(cx);
        let landscape_on = content.read(cx).state_for_test().read(cx).print.landscape;
        assert!(
            landscape_on,
            "the landscape button still drives the orientation the dialog prints with"
        );
    })
    .expect("test window remains open");
}

/// The printed Width field is editable: a typed size becomes the scale
/// percentage the dialog already drives, and it leaves Scale to Fit.
#[gpui_kit::test]
fn the_printed_size_fields_edit_the_scale(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        open_print_dialog(&content, window, cx);
        let state = content.read(cx).state_for_test();
        assert!(
            state.read(cx).print.scale_to_fit,
            "the dialog starts in Scale to Fit, so the percentage is not yet the driver"
        );

        window.click("print-width", cx);
        window.render_frame(cx);
        let width_seed: f64 = num_session(&content, cx)
            .expect("the Width field opens an edit session")
            .edit
            .parse()
            .expect("the Width seed is the number the row shows");
        window.press("escape", cx);

        window.click("print-height", cx);
        window.render_frame(cx);
        let height_seed: f64 = num_session(&content, cx)
            .expect("the Height field opens an edit session")
            .edit
            .parse()
            .expect("the Height seed is the number the row shows");
        window.press("escape", cx);
        assert!(
            (width_seed - height_seed).abs() > 0.05,
            "each axis seeds its own size, got {width_seed} and {height_seed}"
        );

        let basis_w = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .print
            .size_basis
            .map(|(w, _)| w);
        window.click("print-width", cx);
        window.render_frame(cx);
        let basis_w = basis_w.unwrap_or_else(|| {
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .print
                .size_basis
                .expect("size basis recorded")
                .0
        });
        let expected = (height_seed / basis_w * 100.0).round().clamp(10.0, 400.0) as u32;
        for key in height_seed.to_string().chars() {
            window.press(&key.to_string(), cx);
        }
        window.press("enter", cx);
        window.render_frame(cx);
        let state = content.read(cx).state_for_test();
        assert_eq!(
            state.read(cx).print.scale_percent,
            expected,
            "a typed Width sets the scale the dialog prints with"
        );
        assert!(
            !state.read(cx).print.scale_to_fit,
            "an edited size leaves Scale to Fit"
        );
    })
    .expect("test window remains open");
}

/// Stores what the driver answered and lays the dialog out again.
fn set_driver_papers(
    window: &mut gpui_kit::Window,
    content: &Entity<App>,
    cx: &mut gpui_kit::App,
    papers: Option<Vec<crate::services::print::PaperSize>>,
    error: Option<String>,
) {
    content.update(cx, |app, cx| {
        app.state_for_test().update(cx, |state, _| {
            crate::app::commands::apply_print_papers(&mut state.print, papers, error);
        });
    });
    window.render_frame(cx);
}

/// Driver papers populate the picker directly; empty and failed keep fallback notices.
#[gpui_kit::test]
fn the_paper_row_reports_what_the_driver_lists(cx: &mut gpui_kit::TestAppContext) {
    use crate::services::print::PaperSize;

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        open_print_dialog(&content, window, cx);
        window.click("print-paper", cx);
        window.render_frame(cx);

        set_driver_papers(window, &content, cx, None, None);
        assert!(
            window.try_find("print-paper-unknown").is_some(),
            "an unanswered platform says so on its own row"
        );
        assert!(window.try_find("print-paper-reported").is_none());
        assert!(window.try_find("print-paper-error").is_none());

        set_driver_papers(
            window,
            &content,
            cx,
            Some(vec![
                PaperSize {
                    name: "A4 (210 x 297 mm)".to_string(),
                    index: 9,
                    width_mm: 210.0,
                    height_mm: 297.0,
                },
                PaperSize {
                    name: "Letter".to_string(),
                    index: 1,
                    width_mm: 215.9,
                    height_mm: 279.4,
                },
            ]),
            None,
        );
        assert!(
            window.try_find("print-paper-option-0").is_some()
                && window.try_find("print-paper-option-1").is_some()
                && window.try_find("print-paper-option-2").is_none(),
            "driver papers populate the selectable options directly"
        );
        assert!(
            window.try_find("print-paper-reported").is_none(),
            "selectable driver papers drop the redundant read-only footer"
        );
        assert!(window.try_find("print-paper-unknown").is_none());

        set_driver_papers(window, &content, cx, Some(Vec::new()), None);
        assert!(
            window.try_find("print-paper-option-3").is_some(),
            "empty driver list falls back to built-in PRINT_PAPERS"
        );
        assert!(window.try_find("print-paper-reported").is_none());
        assert!(window.try_find("print-paper-unknown").is_none());

        set_driver_papers(
            window,
            &content,
            cx,
            None,
            Some("Failed to enumerate printer papers".into()),
        );
        assert!(
            window.try_find("print-paper-error").is_some(),
            "a failed enumeration reports its reason rather than an empty list"
        );
    })
    .expect("test window remains open");
}

/// Picking a printer asks that printer's driver, because another printer has a
/// different list. Only Windows has an enumerator; there the answer is either
/// the sizes or the reason it failed, never a silent nothing.
#[cfg(windows)]
#[gpui_kit::test]
fn picking_a_printer_asks_its_driver_for_its_paper_sizes(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        open_print_dialog(&content, window, cx);
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.print.papers = None;
                state.print.papers_error = None;
            });
        });
        window.render_frame(cx);

        window.click("print-printer-trigger", cx);
        window.render_frame(cx);
        window.click("print-printer-option-1", cx);
        window.render_frame(cx);

        let state = content.read(cx).state_for_test().read(cx);
        assert_eq!(
            state.print.printer, 1,
            "the pick selects the second printer"
        );
        assert!(
            state.print.papers.is_some() || state.print.papers_error.is_some(),
            "the pick enumerates the new printer's papers, or records why it could not"
        );
    })
    .expect("test window remains open");
}

/// The preview card names the live document, not a hardcoded demo name.
#[gpui_kit::test]
fn the_print_preview_names_the_live_document(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        open_print_dialog(&content, window, cx);
        let name = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .document_name
            .clone();
        assert_eq!(
            window.find("print-preview-doc-name").label(),
            Some(name.as_str()),
            "the preview names the document on screen"
        );
    })
    .expect("test window remains open");
}

/// One Print dropdown at a time, and a click on the dialog body closes it.
#[gpui_kit::test]
fn print_selectors_are_exclusive_and_a_body_click_closes_them(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        open_print_dialog(&content, window, cx);
        window.click("print-printer-trigger", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("print-printer-panel").is_some(),
            "the printer list opens"
        );
        window.click("print-unit", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("print-printer-panel").is_none(),
            "the unit select closes the printer list"
        );
        assert!(window.try_find("print-unit-panel").is_some());
        window.click("print-paper", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("print-unit-panel").is_none(),
            "the paper select closes the unit list"
        );
        assert!(window.try_find("print-paper-panel").is_some());
        window.click("print-preview-doc-name", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("print-paper-panel").is_none(),
            "a body click closes the open list"
        );
    })
    .expect("test window remains open");
}

/// Both inspector sections expanded overflow, and the wheel scrolls them.
#[gpui_kit::test]
fn the_print_inspector_scrolls_when_both_sections_open(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        open_print_dialog(&content, window, cx);
        window.click("print-color-header", cx);
        window.render_frame(cx);
        let before = window.find("print-scale-track").bounds();
        window.scroll(
            "print-inspector-frame",
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(-120.))),
            cx,
        );
        window.render_frame(cx);
        let after = window.find("print-scale-track").bounds();
        assert!(
            after.origin.y < before.origin.y,
            "the wheel scrolls the inspector: {before:?} -> {after:?}"
        );
    })
    .expect("test window remains open");
}

/// The Scale % box is an editable numeric field like Copies/Width/Height.
#[gpui_kit::test]
fn the_scale_percentage_box_is_editable(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        open_print_dialog(&content, window, cx);
        window.click("print-scale", cx);
        window.render_frame(cx);
        assert!(
            num_session(&content, cx).is_some(),
            "the Scale box opens an edit session"
        );
        for key in ["1", "5", "0"] {
            window.press(key, cx);
        }
        window.press("enter", cx);
        window.render_frame(cx);
        let state = content.read(cx).state_for_test();
        assert_eq!(state.read(cx).print.scale_percent, 150);
        assert!(
            !state.read(cx).print.scale_to_fit,
            "a typed scale leaves Scale to Fit"
        );
    })
    .expect("test window remains open");
}

/// Cancelling the Scale edit keeps Scale to Fit as it was.
#[gpui_kit::test]
fn cancelling_the_scale_edit_keeps_scale_to_fit(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        open_print_dialog(&content, window, cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .print
                .scale_to_fit
        );
        window.click("print-scale", cx);
        window.render_frame(cx);
        window.press("escape", cx);
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .print
                .scale_to_fit,
            "cancel must not turn Scale to Fit off"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn print_margins_field_edits_and_reverts(cx: &mut gpui_kit::TestAppContext) {
    use std::sync::{Arc, Mutex};

    struct MarginRecorder(Mutex<Vec<[f64; 4]>>);
    impl crate::services::print::PrintDispatch for MarginRecorder {
        fn print(
            &self,
            request: &crate::services::print::PrintRequest<'_>,
            _cancellation: &crate::services::print::PrintCancellation,
        ) -> Result<(), crate::services::print::PrintError> {
            self.0.lock().unwrap().push(request.settings.margins_mm());
            Ok(())
        }
    }

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let recorder = Arc::new(MarginRecorder(Mutex::new(Vec::new())));
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, _| {
            app.set_print_backend_for_test(
                Arc::clone(&recorder) as Arc<dyn crate::services::print::PrintDispatch>
            );
        });
        open_print_dialog(&content, window, cx);
        set_driver_papers(window, &content, cx, None, None);
        let initial_doc_frame = row_frame(window, "print-preview-doc");

        assert!(
            window.try_find("print-margins").is_some(),
            "Margins row must expose an editable numeric field"
        );
        window.click("print-margins", cx);
        window.render_frame(cx);
        for key in ["2", "0"] {
            window.press(key, cx);
        }
        window.press("enter", cx);
        window.render_frame(cx);
        let margins_mm = content.read(cx).state_for_test().read(cx).print.margins_mm;
        assert!(
            (margins_mm - 20.0).abs() < 1e-6,
            "typing 20 mm sets margins_mm to 20.0, got {margins_mm}"
        );
        let shrunk_doc_frame = row_frame(window, "print-preview-doc");
        assert!(
            shrunk_doc_frame[2] < initial_doc_frame[2],
            "larger margins must shrink the preview document rect: {initial_doc_frame:?} -> {shrunk_doc_frame:?}"
        );

        // Switching units preserves physical mm and converts typed values back to mm.
        for (unit_option, expected_preserved, keys, expected_mm) in [
            ("print-unit-option-1", 20.0, vec!["1", ".", "5"], 15.0),
            ("print-unit-option-2", 15.0, vec!["1"], 25.4),
            ("print-unit-option-3", 25.4, vec!["3", "0", "0"], 25.4),
        ] {
            window.click("print-unit", cx);
            window.render_frame(cx);
            window.click(unit_option, cx);
            window.render_frame(cx);
            let preserved = content.read(cx).state_for_test().read(cx).print.margins_mm;
            assert!(
                (preserved - expected_preserved).abs() < 1e-6,
                "unit switch must preserve physical mm ({expected_preserved}), got {preserved}"
            );
            window.click("print-margins", cx);
            window.render_frame(cx);
            for key in keys {
                window.press(key, cx);
            }
            window.press("enter", cx);
            window.render_frame(cx);
            let updated = content.read(cx).state_for_test().read(cx).print.margins_mm;
            assert!(
                (updated - expected_mm).abs() < 1e-6,
                "expected {expected_mm} mm after edit, got {updated}"
            );
        }

        // Switch back to mm and verify clamp (< half paper short edge) and negative rejection.
        window.click("print-unit", cx);
        window.render_frame(cx);
        window.click("print-unit-option-0", cx);
        window.render_frame(cx);

        window.click("print-margins", cx);
        window.render_frame(cx);
        for key in ["5", "0", "0"] {
            window.press(key, cx);
        }
        window.press("enter", cx);
        window.render_frame(cx);
        let clamped = content.read(cx).state_for_test().read(cx).print.margins_mm;
        assert!(
            clamped > 0.0 && clamped * 2.0 < 210.0,
            "margin must clamp below half of A4 short edge (210 mm), got {clamped}"
        );

        window.click("print-margins", cx);
        window.render_frame(cx);
        for key in ["-", "5"] {
            window.press(key, cx);
        }
        window.press("enter", cx);
        window.render_frame(cx);
        assert!(
            num_session(&content, cx).is_none(),
            "Enter after -5 must close num_field, got {:?}",
            num_session(&content, cx)
        );
        let after_negative = content.read(cx).state_for_test().read(cx).print.margins_mm;
        assert!(
            (after_negative - clamped).abs() < 1e-6,
            "negative margin input must be rejected, got {after_negative}"
        );

        // Escape restores the exact physical mm even when displayed in inches.
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.print.margins_mm = 12.34;
                state.print.unit = "in".to_string();
            });
            cx.notify();
        });
        window.render_frame(cx);
        window.click("print-margins", cx);
        window.render_frame(cx);
        let opened_for_escape = num_session(&content, cx);
        window.press("2", cx);
        window.render_frame(cx);
        let after_two = content.read(cx).state_for_test().read(cx).print.margins_mm;
        window.press("escape", cx);
        window.render_frame(cx);
        let reverted = content.read(cx).state_for_test().read(cx).print.margins_mm;
        assert!(
            (reverted - 12.34).abs() < 1e-6,
            "Escape must restore exact margins_mm (12.34), got {reverted} (opened={opened_for_escape:?}, after_two={after_two})"
        );

        window.click("print-confirm", cx);
        window.render_frame(cx);
    })
    .expect("test window remains open");
    cx.run_until_parked();
    let recorded = recorder.0.lock().unwrap();
    assert_eq!(recorded.as_slice(), &[[12.34; 4]]);
}

#[gpui_kit::test]
fn selecting_driver_paper_updates_print_settings(cx: &mut gpui_kit::TestAppContext) {
    use crate::services::print::PaperSize;
    use std::sync::{Arc, Mutex};

    struct PaperRecorder(Mutex<Vec<(i16, (f64, f64))>>);
    impl crate::services::print::PrintDispatch for PaperRecorder {
        fn print(
            &self,
            request: &crate::services::print::PrintRequest<'_>,
            _cancellation: &crate::services::print::PrintCancellation,
        ) -> Result<(), crate::services::print::PrintError> {
            self.0.lock().unwrap().push((
                request.settings.paper_index(),
                request.settings.oriented_dimensions(),
            ));
            Ok(())
        }
    }

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let recorder = Arc::new(PaperRecorder(Mutex::new(Vec::new())));
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, _| {
            app.set_print_backend_for_test(
                Arc::clone(&recorder) as Arc<dyn crate::services::print::PrintDispatch>
            );
        });
        open_print_dialog(&content, window, cx);
        set_driver_papers(
            window,
            &content,
            cx,
            Some(vec![
                PaperSize {
                    name: "Index Card".to_string(),
                    index: 120,
                    width_mm: 100.0,
                    height_mm: 150.0,
                },
                PaperSize {
                    name: "Narrow Banner".to_string(),
                    index: 256,
                    width_mm: 120.0,
                    height_mm: 300.0,
                },
            ]),
            None,
        );
        let first_page = row_frame(window, "print-preview-page");
        window.click("print-paper", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("print-paper-reported").is_none(),
            "driver papers are selectable options, not a redundant read-only footer"
        );
        window.click("print-paper-option-1", cx);
        window.render_frame(cx);
        let second_page = row_frame(window, "print-preview-page");
        let second_aspect = second_page[2] / second_page[3];
        assert!(
            (second_aspect - 120.0 / 300.0).abs() < 0.02,
            "preview page aspect must follow selected driver paper (0.4), got {second_aspect} (before: {first_page:?}, after: {second_page:?})"
        );
        window.click("print-confirm", cx);
        window.render_frame(cx);
    })
    .expect("test window remains open");
    cx.run_until_parked();
    let recorded = recorder.0.lock().unwrap();
    assert_eq!(recorded.as_slice(), &[(256, (120.0, 300.0))]);
}

#[gpui_kit::test]
fn printer_switch_clamps_and_rematches_paper_index(cx: &mut gpui_kit::TestAppContext) {
    use crate::services::print::PaperSize;

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        open_print_dialog(&content, window, cx);
        let five_papers: Vec<PaperSize> = (0..5)
            .map(|i| PaperSize {
                name: format!("Custom {i}"),
                index: 100 + i as i16,
                width_mm: 100.0 + i as f64 * 10.0,
                height_mm: 200.0,
            })
            .collect();
        set_driver_papers(window, &content, cx, Some(five_papers), None);
        window.click("print-paper", cx);
        window.render_frame(cx);
        window.click("print-paper-option-4", cx);
        window.render_frame(cx);
        assert_eq!(content.read(cx).state_for_test().read(cx).print.paper, 4);

        // Switching to a smaller printer list with no matching name or A4 clamps to 0.
        set_driver_papers(
            window,
            &content,
            cx,
            Some(vec![
                PaperSize {
                    name: "Photo 4x6".to_string(),
                    index: 70,
                    width_mm: 101.6,
                    height_mm: 152.4,
                },
                PaperSize {
                    name: "Letter".to_string(),
                    index: 1,
                    width_mm: 215.9,
                    height_mm: 279.4,
                },
            ]),
            None,
        );
        assert_eq!(content.read(cx).state_for_test().read(cx).print.paper, 0);

        // Switching to a list containing A4 (DMPAPER_A4 = 9) selects A4 when prior is absent.
        set_driver_papers(
            window,
            &content,
            cx,
            Some(vec![
                PaperSize {
                    name: "B5".to_string(),
                    index: 13,
                    width_mm: 182.0,
                    height_mm: 257.0,
                },
                PaperSize {
                    name: "A4 (210 x 297 mm)".to_string(),
                    index: 9,
                    width_mm: 210.0,
                    height_mm: 297.0,
                },
            ]),
            None,
        );
        assert_eq!(content.read(cx).state_for_test().read(cx).print.paper, 1);

        // Re-matching the prior selected name wins over position.
        set_driver_papers(
            window,
            &content,
            cx,
            Some(vec![PaperSize {
                name: "A4 (210 x 297 mm)".to_string(),
                index: 9,
                width_mm: 210.0,
                height_mm: 297.0,
            }]),
            None,
        );
        assert_eq!(content.read(cx).state_for_test().read(cx).print.paper, 0);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn print_margins_reclick_unit_and_paper_switch_stay_consistent(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        open_print_dialog(&content, window, cx);
        set_driver_papers(window, &content, cx, None, None);

        // Re-clicking an active margin edit keeps the original pre-edit snapshot for Escape.
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.print.margins_mm = 12.34;
                state.print.unit = "mm".to_string();
            });
            cx.notify();
        });
        window.render_frame(cx);
        window.click("print-margins", cx);
        window.render_frame(cx);
        for key in ["2", "0"] {
            window.press(key, cx);
        }
        window.render_frame(cx);
        window.click("print-margins", cx);
        window.render_frame(cx);
        window.press("escape", cx);
        window.render_frame(cx);
        let reverted = content.read(cx).state_for_test().read(cx).print.margins_mm;
        assert!(
            (reverted - 12.34).abs() < 1e-6,
            "re-clicking active margin field must keep original snapshot (12.34), got {reverted}"
        );

        // Switching print-unit while editing print-margins commits the edit first.
        window.click("print-margins", cx);
        window.render_frame(cx);
        for key in ["2", "0"] {
            window.press(key, cx);
        }
        window.render_frame(cx);
        window.click("print-unit", cx);
        window.render_frame(cx);
        window.click("print-unit-option-2", cx);
        window.render_frame(cx);
        assert!(
            num_session(&content, cx).is_none(),
            "changing unit must finish the open margin edit"
        );
        window.press("backspace", cx);
        window.render_frame(cx);
        let after_unit = content.read(cx).state_for_test().read(cx).print.margins_mm;
        assert!(
            (after_unit - 20.0).abs() < 1e-6,
            "Backspace after unit switch must not reinterpret old mm buffer as inches: {after_unit}"
        );

        // Switching to a narrower paper (A5) while editing a large A4 margin finishes & clamps it.
        window.click("print-unit", cx);
        window.render_frame(cx);
        window.click("print-unit-option-0", cx);
        window.render_frame(cx);
        window.click("print-margins", cx);
        window.render_frame(cx);
        for key in ["1", "0", "0"] {
            window.press(key, cx);
        }
        window.render_frame(cx);
        window.click("print-paper", cx);
        window.render_frame(cx);
        window.click("print-paper-option-3", cx);
        window.render_frame(cx);
        assert!(
            num_session(&content, cx).is_none(),
            "changing paper must finish the open margin edit"
        );
        let clamped_a5 = content.read(cx).state_for_test().read(cx).print.margins_mm;
        assert!(
            clamped_a5 > 0.0 && clamped_a5 * 2.0 < 148.0,
            "switching to A5 must clamp margin below half of 148 mm, got {clamped_a5}"
        );
    })
    .expect("test window remains open");
}
