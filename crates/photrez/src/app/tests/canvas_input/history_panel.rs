//! The History panel's own behaviour: the core entry list, jumping to an entry, the
//! version a new document starts at, and the latency of a row jump.

use super::*;

#[gpui_kit::test]
fn history_panel_lists_and_jumps_core_entries(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 2.0);
        window.render_frame(cx);
        let (w, h, blank) = pixels(&content, cx);
        let doc = (w, h);
        drag_doc(window, doc, (0.5, 0.5), (1.5, 0.5), cx);
        let (_, _, first) = pixels(&content, cx);
        drag_doc(window, doc, (0.5, 0.5), (1.5, 1.0), cx);
        let (_, _, second) = pixels(&content, cx);
        assert_ne!(first, second);

        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.layer_tab = crate::state::LayerTab::History
            });
        });
        window.render_frame(cx);
        let rows = content.read(cx).state_for_test().read(cx).history.clone();
        assert_eq!(rows.len(), 3, "Open plus two strokes");
        assert_eq!(rows[0].label, "Open");
        assert_eq!(rows[1].label, "Brush");
        assert_eq!(rows[2].label, "Brush");
        assert!(rows[2].current, "the newest entry is current");

        window.click("history-row-1", cx);
        window.render_frame(cx);
        assert_eq!(
            pixels(&content, cx).2,
            first,
            "clicking the first stroke restores its pixels"
        );
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .history
                .iter()
                .find(|row| row.current)
                .is_some_and(|row| row.label != "Open")
        );

        window.click("history-row-2", cx);
        window.render_frame(cx);
        assert_eq!(pixels(&content, cx).2, second);

        window.click("history-row-0", cx);
        window.render_frame(cx);
        assert_eq!(
            pixels(&content, cx).2,
            blank,
            "the Open row reverts every entry"
        );
    })
    .expect("test window remains open");
}

/// A freshly created document starts its history at `Open`:
/// seeding the layer is not an edit and must not add an entry.
#[gpui_kit::test]
fn new_document_history_starts_at_open(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 300, cx).expect("blank document")
        });
        window.render_frame(cx);
        let rows = content.read(cx).state_for_test().read(cx).history.clone();
        assert_eq!(
            rows.len(),
            1,
            "a new document's stack is Open alone: {rows:?}"
        );
        assert_eq!(rows[0].label, "Open");
        assert!(rows[0].current);
    })
    .expect("test window remains open");
}

/// A History jump closes an open text editor before stepping.
#[gpui_kit::test]
fn jumping_history_closes_an_open_text_edit(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        let (w, h, _) = pixels(&content, cx);
        drag_doc(window, (w, h), (1.0, 0.5), (1.0, 0.5), cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .text_edit
                .is_some(),
            "the click opens the text editor"
        );
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.layer_tab = crate::state::LayerTab::History
            });
            cx.notify();
        });
        window.render_frame(cx);
        window.click("history-row-0", cx);
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .text_edit
                .is_none(),
            "the history jump closes the text editor"
        );
    })
    .expect("test window remains open");
}
