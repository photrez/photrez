use super::*;
use gpui_kit::test::TestWindowExt as _;

#[gpui_kit::test]
fn printer_setup_header_collapses_and_expands(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        super::print::open_print_dialog(&content, window, cx);
        assert!(
            window.try_find("print-setup-header").is_some(),
            "Printer Setup header must be clickable"
        );
        assert!(window.try_find("print-copies").is_some());
        window.click("print-setup-header", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("print-copies").is_none(),
            "collapsing Printer Setup must hide its body"
        );
        window.click("print-setup-header", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("print-copies").is_some(),
            "re-expanding Printer Setup must restore its body"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn unchecking_center_shows_top_and_left_offset_controls(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        super::print::open_print_dialog(&content, window, cx);
        assert!(
            window.try_find("print-top").is_none(),
            "Top offset stays hidden while Center on Page is checked"
        );
        window.click("print-center", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("print-top").is_some(),
            "unchecking Center on Page must reveal Top offset control"
        );
        assert!(
            window.try_find("print-left").is_some(),
            "unchecking Center on Page must reveal Left offset control"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn print_preview_renders_document_image_inside_doc_rect(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        super::print::open_print_dialog(&content, window, cx);
    })
    .expect("test window remains open");
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let img_bounds = window.find("print-preview-image").bounds();
        assert!(
            f32::from(img_bounds.size.width) > 0.0 && f32::from(img_bounds.size.height) > 0.0,
            "print preview must paint the rendered document image"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn print_scale_to_fit_toggle_restores_previous_scale(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        super::print::open_print_dialog(&content, window, cx);
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.print.scale_to_fit = false;
                state.print.scale_percent = 175;
            });
        });
        window.render_frame(cx);
        // Enable Scale to Fit, then disable it: 175% must be restored.
        window.click("print-scale-fit", cx);
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .print
                .scale_to_fit
        );
        window.click("print-scale-fit", cx);
        window.render_frame(cx);
        let print = &content.read(cx).state_for_test().read(cx).print;
        assert!(!print.scale_to_fit);
        assert_eq!(
            print.scale_percent, 175,
            "unchecking Scale to Fit must restore pre-fit scale"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn print_now_runs_async_and_shows_sent_feedback_before_closing(cx: &mut gpui_kit::TestAppContext) {
    struct OkPrint;
    impl crate::services::print::PrintDispatch for OkPrint {
        fn print(
            &self,
            _request: &crate::services::print::PrintRequest<'_>,
            _cancellation: &crate::services::print::PrintCancellation,
        ) -> Result<(), crate::services::print::PrintError> {
            Ok(())
        }
    }

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, _| {
            app.set_print_backend_for_test(std::sync::Arc::new(OkPrint));
        });
        super::print::open_print_dialog(&content, window, cx);
        window.click("print-confirm", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            Some(crate::state::DialogId::Print),
            "print_now must keep the dialog open while spooling async"
        );
        assert_eq!(
            content.read(cx).state_for_test().read(cx).print.job_status,
            crate::state::PrintJobStatus::Preparing
        );
    })
    .expect("test window remains open");
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).print.job_status,
            crate::state::PrintJobStatus::Sent,
            "completed async print must show Sent status before auto-closing"
        );
        assert!(window.try_find("print-sent-banner").is_some());
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn print_scale_100_percent_uses_physical_300_ppi_size(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(800, 600, cx).expect("800x600 doc");
        });
        super::print::open_print_dialog(&content, window, cx);
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.print.scale_to_fit = false;
                state.print.scale_percent = 100;
            });
        });
        window.render_frame(cx);
        let page = window.find("print-preview-page").bounds();
        let doc = window.find("print-preview-doc").bounds();
        // At 100% physical 300 PPI, 800px is ~67.7mm (~32% of A4 width).
        let width_ratio = f32::from(doc.size.width) / f32::from(page.size.width);
        assert!(
            (0.28..0.38).contains(&width_ratio),
            "100% scale must reflect 300 PPI physical size (~32% of A4), got ratio {width_ratio:.3}"
        );
    })
    .expect("test window remains open");
}
