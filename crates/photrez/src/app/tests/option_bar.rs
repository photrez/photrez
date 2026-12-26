//! The option bar under live tool state: which controls mount inline, which
//! fold into the overflow dropdown, and what a stepper or tooltip does to the
//! running tool.

use super::canvas_input::{drag_doc, history_cursor, pixels, set_tool, tab_to_canvas};
use super::*;
use crate::state::ToolId;
use gpui_kit::test::TestWindowExt as _;

/// One shared text-layer creation leg: the fixture bar must drive a real
/// non-background layer, so the tests type one character into a text drag.
fn create_typed_text_layer(
    window: &mut gpui_kit::Window,
    content: &Entity<App>,
    cx: &mut gpui_kit::App,
) {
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
}

#[gpui_kit::test]
fn option_bar_steppers_change_the_live_tool_settings(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 1.0);
        window.render_frame(cx);
        window.click("opt-brush-opacity", cx);
        window.press("9", cx);
        window.press("0", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        let opacity = content.read(cx).state_for_test().read(cx).brush.opacity;
        assert!((opacity - 0.9).abs() < 1e-6, "opacity={opacity}");
        window.click("opt-brush-smoothing", cx);
        window.press("5", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).brush.smoothing,
            5.0
        );

        set_tool(&content, cx, ToolId::PaintBucket, 1.0);
        window.render_frame(cx);
        window.click("opt-tol-64", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).fill_tolerance,
            64
        );
    })
    .expect("test window remains open");
}
/// The Brush bar keeps its secondary controls inline at the real viewports.
#[gpui_kit::test]
fn brush_controls_stay_inline_at_the_real_viewports(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 1.0);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-more").is_none(),
            "the brush bar folds nothing at 757 content px"
        );
        for id in ["opt-brush-flow", "opt-brush-smoothing", "opt-brush-preset"] {
            assert!(
                window.find(id).visible(),
                "{id} must be inline at 757 content px"
            );
        }
        assert!(
            window.try_find("opt-brush-size-slider").is_none(),
            "the size slider waits for its 820 px budget"
        );

        set_tool(&content, cx, ToolId::Eraser, 1.0);
        window.render_frame(cx);
        assert!(window.try_find("opt-brush-flow").is_some());
        let helper = window.try_find("opt-brush-hard100").expect("helper mounts");
        let row = window.find("option-bar-eraser").bounds();
        let helper_bounds = helper.bounds();
        assert!(
            f32::from(helper_bounds.origin.x) + f32::from(helper_bounds.size.width)
                <= f32::from(row.origin.x) + f32::from(row.size.width),
            "the eraser helper stays inside the row: {helper_bounds:?} in {row:?}"
        );
        super::tools::set_state(&content, cx, |state| {
            state.eraser.hardness = 0.2;
            state.eraser.opacity = 0.3;
            state.eraser.flow = 0.4;
            state.eraser_preset_index = 2;
        });
        window.render_frame(cx);
        window.click("opt-brush-hard100", cx);
        window.render_frame(cx);
        let state = content.read(cx).state_for_test().read(cx);
        assert_eq!(state.eraser.hardness, 1.0, "Hard 100 sets full hardness");
        assert_eq!(state.eraser.opacity, 1.0, "Hard 100 sets full strength");
        assert_eq!(state.eraser.flow, 1.0, "Hard 100 sets full flow");
        assert_eq!(
            state.eraser_preset_index,
            usize::MAX,
            "Hard 100 clears the eraser preset to Custom"
        );
    })
    .expect("test window remains open");

    // 1000 px viewport: 415 px bar, 391 px content - below every brush budget.
    let (window, content, _source) = mount_fixture_app_sized(cx, &directory, 1200.0);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Eraser, 1.0);
        window.render_frame(cx);
        assert!(
            window.find("opt-more").visible(),
            "the overflow trigger mounts below the brush budget"
        );
        for id in [
            "opt-brush-flow",
            "opt-brush-smoothing",
            "opt-brush-preset",
            "opt-brush-hard100",
        ] {
            assert!(
                window.try_find(id).is_none(),
                "{id} must stay folded below the budget"
            );
        }
        window.click("opt-more", cx);
        window.render_frame(cx);
        for id in [
            "opt-more-panel",
            "opt-brush-flow",
            "opt-brush-smoothing",
            "opt-brush-preset",
            "opt-more-hard100",
        ] {
            assert!(
                window.try_find(id).is_some(),
                "the overflow panel carries {id}"
            );
        }
        window.press("escape", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-more-panel").is_none(),
            "Escape closes the overflow panel"
        );
    })
    .expect("narrow test window remains open");
}
/// The brush overflow publishes its rect, so a click away dismisses it.
#[gpui_kit::test]
fn brush_overflow_closes_on_a_click_away(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    // 1000 px viewport: 391 px content, below the brush budget, so More exists.
    let (window, content, _source) = mount_fixture_app_sized(cx, &directory, 1200.0);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 1.0);
        window.render_frame(cx);
        window.click("opt-more", cx);
        window.render_frame(cx);
        assert!(window.try_find("opt-more-panel").is_some());
        window.click("canvas-hitbox", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-more-panel").is_none(),
            "a click away dismisses the brush overflow"
        );
        assert!(
            !content.read(cx).state_for_test().read(cx).more_open,
            "the overflow state closes with the panel"
        );
    })
    .expect("test window remains open");
}

/// The selection flyout routes through `select_canvas_tool` and keeps Ellipse.
#[gpui_kit::test]
fn selection_flyout_routes_through_select_canvas_tool(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| app.select_canvas_tool(ToolId::Crop, cx));
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .crop
                .rect
                .is_some(),
            "entering Crop seeds a frame the flyout must clear"
        );
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                state.selection_flyout_open = true;
            });
        });
        window.render_frame(cx);
        window.click("variant-ellipse", cx);
        window.render_frame(cx);
        let state = content.read(cx).state_for_test().read(cx);
        assert_eq!(state.active_tool, ToolId::Selection);
        assert_eq!(state.selection_shape, crate::state::SelectionShape::Ellipse);
        assert!(state.crop.rect.is_none(), "the tool switch clears the crop");
        assert!(!state.selection_flyout_open, "the flyout closes");
    })
    .expect("test window remains open");
}

/// A position lock leaves X/Y inert while the rotation cell stays live.
#[gpui_kit::test]
fn position_lock_disables_the_move_bar_cells(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Move, 1.0);
        let core_id = content
            .read(cx)
            .selected_layer_for_cursor(cx)
            .expect("a layer is selected")
            .1
            .id;
        content.update(cx, |app, cx| {
            app.toggle_layer_lock(core_id, photrez_core::protocol::LockKind::Position, cx);
        });
        window.render_frame(cx);
        window.click("num-x", cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .num_field
                .is_none(),
            "the locked X cell opens no edit"
        );
        window.click("num-y", cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .num_field
                .is_none(),
            "the locked Y cell opens no edit"
        );
        window.click("num-r", cx);
        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .num_field
                .as_ref()
                .map(|field| field.id),
            Some("num-r"),
            "rotation stays editable"
        );
        window.press("escape", cx);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn option_bar_controls_show_hover_tooltips(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let _ = cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Shape, 1.0);
        window.render_frame(cx);
        window.hover("opt-shape-kind", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-shape-kind-tooltip").is_none(),
            "the shape tooltip waits out the hover delay"
        );
    });
    settle_tooltip(cx, window, |window, cx| {
        assert!(
            window.try_find("opt-shape-kind-tooltip").is_some(),
            "hovering the shape control shows its tooltip"
        );
        window.hover("canvas-hitbox", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-shape-kind-tooltip").is_none(),
            "leaving the control hides the tooltip"
        );
        window.hover("canvas-hitbox", cx);
        window.render_frame(cx);
        window.click("opt-fill-popover", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-fill-color").is_some(),
            "Fill defaults on, so the popover mounts the swatch"
        );
        window.hover("opt-fill-color", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-fill-color-tooltip").is_none(),
            "the fill swatch's tooltip waits out the delay"
        );
    });
    settle_tooltip(cx, window, |window, cx| {
        assert!(
            window.try_find("opt-fill-color-tooltip").is_some(),
            "the fill swatch carries its fill-color tooltip"
        );
        window.hover("canvas-hitbox", cx);
        window.render_frame(cx);
        window.click("opt-shape-stroke", cx);
        window.render_frame(cx);
        window.click("opt-stroke-enable", cx);
        window.render_frame(cx);
        window.click("opt-fill-popover", cx);
        window.render_frame(cx);
        window.click("opt-fill-none", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-fill-color").is_none(),
            "the fill swatch unmounts once Fill is off"
        );
        window.click("opt-fill-solid", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-fill-color").is_some(),
            "re-enabling Fill remounts the swatch"
        );
        window.hover("opt-shape-stroke", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-shape-stroke-tooltip").is_none(),
            "the stroke tooltip waits out the delay"
        );
    });
    settle_tooltip(cx, window, |window, cx| {
        assert!(
            window.try_find("opt-shape-stroke-tooltip").is_some(),
            "the stroke pill carries its stroke-options tooltip"
        );
        window.hover("canvas-hitbox", cx);
        window.render_frame(cx);

        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        window.hover("opt-weight", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-weight-tooltip").is_none(),
            "the weight tooltip waits out the delay"
        );
    });
    settle_tooltip(cx, window, |window, cx| {
        assert!(
            window.try_find("opt-weight-tooltip").is_some(),
            "the weight control carries its own tooltip"
        );
        window.hover("canvas-hitbox", cx);
        window.render_frame(cx);
        window.hover("opt-italic", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-italic-tooltip").is_none(),
            "the italic tooltip waits out the delay"
        );
    });
    settle_tooltip(cx, window, |window, cx| {
        assert!(
            window.try_find("opt-italic-tooltip").is_some(),
            "the italic button carries its tooltip"
        );
        window.hover("canvas-hitbox", cx);
        window.render_frame(cx);
        window.hover("opt-align-left", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-align-left-tooltip").is_none(),
            "the align-left tooltip waits out the delay"
        );
    });
    settle_tooltip(cx, window, |window, cx| {
        assert!(
            window.try_find("opt-align-left-tooltip").is_some(),
            "the align-left button carries its tooltip"
        );
        window.hover("canvas-hitbox", cx);
        window.render_frame(cx);

        set_tool(&content, cx, ToolId::Brush, 1.0);
        window.render_frame(cx);
        window.hover("opt-brush-preset", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-brush-preset-tooltip").is_none(),
            "the preset tooltip waits out the delay"
        );
    });
    settle_tooltip(cx, window, |window, cx| {
        assert!(
            window.try_find("opt-brush-preset-tooltip").is_some(),
            "the brush preset control carries its tooltip"
        );
        window.hover("canvas-hitbox", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-brush-preset-tooltip").is_none(),
            "leaving the preset control hides its tooltip"
        );

        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);
        window.hover("opt-auto-select", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-auto-select-tooltip").is_none(),
            "the auto-select tooltip waits out the delay"
        );
    });
    settle_tooltip(cx, window, |window, cx| {
        let published = {
            let s = content.read(cx).state_for_test().read(cx);
            (s.tooltip.clone(), s.more_open, s.open_select, s.active_tool)
        };
        assert!(
            window.try_find("opt-auto-select-tooltip").is_some(),
            "the auto-select toggle carries its tooltip, published {published:?}"
        );
        window.hover("canvas-hitbox", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-auto-select-tooltip").is_none(),
            "leaving the auto-select toggle hides its tooltip"
        );
        window.hover("opt-snap", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-snap-tooltip").is_none(),
            "the snap tooltip waits out the delay"
        );
    });
    settle_tooltip(cx, window, |window, cx| {
        assert!(
            window.try_find("opt-snap-tooltip").is_some(),
            "the snap toggle carries its tooltip"
        );
        window.hover("canvas-hitbox", cx);
        window.render_frame(cx);
        window.hover("opt-transform", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-transform-tooltip").is_none(),
            "the transform tooltip waits out the delay"
        );
    });
    settle_tooltip(cx, window, |window, _cx| {
        assert!(
            window.try_find("opt-transform-tooltip").is_some(),
            "the transform toggle carries its tooltip"
        );
    });
}
/// The bar's per-tool budgets are evaluated live, not just pinned.
#[gpui_kit::test]
fn option_bar_mounts_controls_per_tool_budget(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app_sized(cx, &directory, 1600.0);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 1.0);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-more").is_none(),
            "the overflow trigger is absent at the wide viewport"
        );
        for id in ["opt-brush-flow", "opt-brush-smoothing", "opt-brush-preset"] {
            assert!(
                window.try_find(id).is_some() && window.find(id).visible(),
                "{id} must be inline at the wide viewport"
            );
        }

        set_tool(&content, cx, ToolId::Eraser, 1.0);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-brush-hard100").is_some()
                && window.find("opt-brush-hard100").visible(),
            "the eraser's full-strength helper is inline at the wide viewport"
        );
    })
    .expect("wide test window remains open");

    // 1366 px: 757 px content - Brush keeps its secondary controls inline.
    let (window, content, _source) = mount_fixture_app_sized(cx, &directory, 1366.0);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 1.0);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-more").is_none(),
            "no overflow trigger at 757 content px for the brush"
        );
        for id in ["opt-brush-flow", "opt-brush-smoothing", "opt-brush-preset"] {
            assert!(
                window.find(id).visible(),
                "{id} must be inline at 757 content px"
            );
        }
        assert!(
            window.try_find("opt-brush-size-slider").is_none(),
            "the brush slider still waits for 820 px"
        );
    })
    .expect("1366 test window remains open");

    // Mirror at 1200 px: the folded controls stay unmounted and the trigger mounts.
    let (window, content, _source) = mount_fixture_app_sized(cx, &directory, 1200.0);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 1.0);
        window.render_frame(cx);
        assert!(
            window.find("opt-more").visible(),
            "the overflow trigger is mounted below the brush budget"
        );
        for id in [
            "opt-brush-flow",
            "opt-brush-smoothing",
            "opt-brush-preset",
            "opt-brush-hard100",
        ] {
            assert!(
                window.try_find(id).is_none(),
                "{id} must stay folded below the budget"
            );
        }
    })
    .expect("narrow test window remains open");
}

/// The wide bar's full-strength helper is the eraser's click target above the
/// breakpoint; only the folded route had its effect proven.
#[gpui_kit::test]
fn inline_full_strength_helper_sets_the_eraser_to_full(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app_sized(cx, &directory, 1600.0);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Eraser, 1.0);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-brush-hard100").is_some()
                && window.find("opt-brush-hard100").visible(),
            "the helper is inline at or above the breakpoint"
        );
        super::tools::set_state(&content, cx, |state| {
            state.eraser.hardness = 0.2;
            state.eraser.opacity = 0.3;
            state.eraser.flow = 0.4;
            state.eraser_preset_index = 2;
        });
        window.render_frame(cx);
        window.click("opt-brush-hard100", cx);
        window.render_frame(cx);
        let state = content.read(cx).state_for_test().read(cx);
        assert_eq!(
            state.eraser.hardness, 1.0,
            "the inline helper sets full hardness"
        );
        assert_eq!(
            state.eraser.opacity, 1.0,
            "the inline helper sets full strength"
        );
        assert_eq!(state.eraser.flow, 1.0, "the inline helper sets full flow");
        assert_eq!(
            state.eraser_preset_index,
            usize::MAX,
            "the inline helper clears the eraser preset to Custom"
        );
    })
    .expect("test window remains open");
}

/// The Move bar's narrow-width overflow is a real panel, not just the
/// trigger: clicking `opt-more` mounts the Align group (six directions), the
/// Flip group, and Reset Transform; Align Left rewrites the selected layer's
/// x to 0 through core history, Flip Horizontal toggles the layer's flip and
/// Reset clears the offsets. Escape and a click anywhere outside the panel
/// dismiss it.
#[gpui_kit::test]
fn move_overflow_panel_aligns_and_resets_the_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        create_typed_text_layer(window, &content, cx);
        content.update(cx, |app, cx| {
            app.nudge_selected_layer(20.0, 5.0, cx)
                .expect("nudge applies");
        });
        set_tool(&content, cx, ToolId::Move, 1.0);
        // Align acts on the multi-selection set, which a canvas click or a
        // Layers row click writes; the text creation only sets the primary row.
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                let primary = state.selected_layer;
                state.selected_layers = vec![primary];
            });
        });
        window.render_frame(cx);
        assert!(
            window.try_find("opt-more").is_some(),
            "the narrow bar renders the overflow trigger"
        );
        assert!(
            window.try_find("opt-reset").is_none(),
            "the inline >=880 px group stays folded at 781 px"
        );

        window.click("opt-more", cx);
        window.render_frame(cx);
        for id in [
            "opt-more-panel",
            "opt-move-align-left",
            "opt-move-align-center-h",
            "opt-move-align-right",
            "opt-move-align-top",
            "opt-move-align-center-v",
            "opt-move-align-bottom",
            "opt-move-flip-h",
            "opt-move-flip-v",
            "opt-move-reset",
        ] {
            assert!(
                window.try_find(id).is_some(),
                "the overflow panel carries {id}"
            );
        }

        window.click("opt-move-reset", cx);
        window.render_frame(cx);
        let before = content
            .read(cx)
            .selected_transform_for_test(cx)
            .expect("the text layer carries a transform");
        let cursor_before_align = history_cursor(&content, cx);
        let panel_bounds = window
            .try_find("opt-more-panel")
            .map(|snapshot| snapshot.bounds());
        let button_bounds = window
            .try_find("opt-move-align-left")
            .map(|snapshot| snapshot.bounds());
        window.click("opt-move-align-left", cx);
        window.render_frame(cx);
        let after = content
            .read(cx)
            .selected_transform_for_test(cx)
            .expect("the text layer carries a transform");
        assert_eq!(
            after.0,
            0.0,
            "align left pins x to the canvas edge; diag {:?} panel {panel_bounds:?} button \
             {button_bounds:?} cursor {cursor_before_align} -> {}",
            {
                let s = content.read(cx).state_for_test().read(cx);
                (
                    s.selected_layer,
                    s.selected_layers.clone(),
                    s.layers
                        .iter()
                        .map(|row| (row.id, row.core_id.clone()))
                        .collect::<Vec<_>>(),
                    s.layer_flags.clone(),
                    s.status_error.clone(),
                    s.more_open,
                    s.active_tool,
                )
            },
            history_cursor(&content, cx)
        );
        assert_eq!(after.1, before.1, "align left leaves y unchanged");

        let flipped = |cx: &mut gpui_kit::App| {
            content
                .update(cx, |app, cx| {
                    app.selected_layer_for_cursor(cx)
                        .map(|(_, layer)| layer.transform.flip_h)
                })
                .expect("the panel leaves a selected layer")
        };
        let flip_cursor = history_cursor(&content, cx);
        assert!(!flipped(cx), "the layer starts unflipped");
        window.click("opt-move-flip-h", cx);
        window.render_frame(cx);
        assert!(flipped(cx), "the flip row toggles the layer transform");
        assert_eq!(
            history_cursor(&content, cx),
            flip_cursor + 1,
            "the flip commits one transform edit"
        );

        content.update(cx, |app, cx| {
            app.nudge_selected_layer(30.0, 12.0, cx)
                .expect("nudge applies");
        });
        window.render_frame(cx);
        window.click("opt-move-reset", cx);
        window.render_frame(cx);
        assert_eq!(
            content
                .read(cx)
                .selected_transform_for_test(cx)
                .map(|transform| (transform.0, transform.1)),
            Some((0.0, 0.0)),
            "reset clears the layer's offsets",
        );

        window.press("escape", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-more-panel").is_none(),
            "Escape closes the overflow panel"
        );

        window.click("opt-more", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-more-panel").is_some(),
            "the trigger reopens the panel"
        );
        window.click("canvas-hitbox", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-more-panel").is_none(),
            "a click outside the panel closes it"
        );
    })
    .expect("test window remains open");
}

/// The Text bar's box-mode control is a two-item list, not a closed
/// trigger: choosing Fixed Box rewrites the selected text layer's
/// `box_mode` to Area through core history (with a box width already
/// seeded), choosing Auto Width returns it to Point with the box
/// dimensions cleared; Escape and an outside click dismiss the list.
#[gpui_kit::test]
fn text_box_mode_list_switches_the_layer_between_modes(cx: &mut gpui_kit::TestAppContext) {
    use photrez_core::document::layer_params::TextBoxMode;
    let directory = TestDirectory::new();
    // Wide enough that the text bar keeps every control inline.
    let (window, content, _source) = mount_fixture_app_sized(cx, &directory, 1600.0);
    cx.update_window(window.into(), |_, window, cx| {
        create_typed_text_layer(window, &content, cx);
        assert!(
            window.try_find("opt-box-mode").is_some(),
            "the text bar renders the box-mode trigger"
        );
        assert!(
            window.try_find("opt-box-mode-panel").is_none(),
            "the list starts closed"
        );

        window.click("opt-box-mode", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-box-mode-panel").is_some(),
            "the trigger opens the box-mode list"
        );
        assert!(window.try_find("opt-box-mode-point").is_some());
        assert!(window.try_find("opt-box-mode-area").is_some());

        window.click("opt-box-mode-area", cx);
        window.render_frame(cx);
        let data = content
            .read(cx)
            .text_layer_data_for_test()
            .expect("text data exists");
        assert_eq!(
            data.box_mode,
            TextBoxMode::Area,
            "Fixed Box writes area mode to the layer"
        );
        assert!(
            data.box_width >= 1.0,
            "area mode carries a box width, got {}",
            data.box_width
        );
        assert!(
            window.try_find("opt-box-mode-panel").is_none(),
            "choosing an option closes the list"
        );

        window.click("opt-box-mode", cx);
        window.render_frame(cx);
        window.press("escape", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-box-mode-panel").is_none(),
            "Escape closes the box-mode list"
        );

        window.click("opt-box-mode", cx);
        window.render_frame(cx);
        window.click("canvas-hitbox", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-box-mode-panel").is_none(),
            "a click outside the list closes it"
        );

        window.click("opt-box-mode", cx);
        window.render_frame(cx);
        window.click("opt-box-mode-point", cx);
        window.render_frame(cx);
        let data = content
            .read(cx)
            .text_layer_data_for_test()
            .expect("text data exists");
        assert_eq!(
            data.box_mode,
            TextBoxMode::Point,
            "Auto Width returns the layer to point mode"
        );
        assert_eq!(data.box_width, 0.0, "point mode clears the box width");
        assert_eq!(data.box_height, 0.0, "point mode clears the box height");
    })
    .expect("test window remains open");
}

/// The Selection bar's overflow trigger hosts the clipboard grid that folds
/// at narrow widths. With no committed selection the rows ignore pointer
/// input; once one exists, Invert rewrites it, Delete clears the selected
/// pixels through core history and Deselect drops it. Escape and
/// an outside click dismiss the panel. The Transform toggle in this panel is
/// not covered: the native edit mode has no bar-click entry point yet.
#[gpui_kit::test]
fn selection_overflow_panel_reaches_the_clipboard_actions(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    // 1200 px viewport: the clipboard actions fold into the overflow trigger.
    let (window, content, _source) = mount_fixture_app_sized(cx, &directory, 1200.0);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Selection, 1.0);
        window.render_frame(cx);
        let trigger = window
            .try_find("opt-more")
            .expect("the selection bar renders the overflow trigger");
        assert!(
            trigger.visible(),
            "the overflow trigger is clickable, got {trigger:?}"
        );
        window.click("opt-more", cx);
        window.render_frame(cx);
        for id in [
            "opt-more-panel",
            "opt-sel-cut",
            "opt-sel-copy",
            "opt-sel-paste",
            "opt-sel-invert",
            "opt-sel-delete",
            "opt-sel-deselect",
        ] {
            assert!(
                window.try_find(id).is_some(),
                "the overflow panel carries {id}"
            );
        }

        // No committed selection yet: the rows stay inert.
        window.click("opt-sel-copy", cx);
        window.render_frame(cx);
        assert!(
            content.read(cx).clipboard_for_test().is_none(),
            "Copy writes nothing without a committed selection"
        );

        content.update(cx, |app, cx| {
            app.select_all(cx).expect("select all commits");
        });
        window.render_frame(cx);
        assert!(
            content.read(cx).core_selection_for_test().is_some(),
            "the fixture carries a committed selection"
        );
        window.click("opt-sel-invert", cx);
        window.render_frame(cx);
        assert_eq!(
            content
                .read(cx)
                .core_selection_for_test()
                .and_then(|selection| selection.inverted),
            Some(true),
            "the panel Invert flips the full-document rect onto its complement, which selects \
             nothing"
        );

        content.update(cx, |app, cx| {
            app.select_all(cx).expect("select all commits");
        });
        window.render_frame(cx);
        let before = pixels(&content, cx).2;
        let cursor_before = history_cursor(&content, cx);
        window.click("opt-sel-delete", cx);
        window.render_frame(cx);
        let after = pixels(&content, cx).2;
        assert_ne!(after, before, "Delete clears the selected pixels");
        assert_eq!(
            history_cursor(&content, cx),
            cursor_before + 1,
            "Delete commits one history entry"
        );
        assert!(
            window.try_find("opt-more-panel").is_some(),
            "the panel stays open after acting"
        );

        content.update(cx, |app, cx| {
            app.select_all(cx).expect("select all commits");
        });
        window.render_frame(cx);
        window.click("opt-sel-deselect", cx);
        window.render_frame(cx);
        assert!(
            content.read(cx).core_selection_for_test().is_none(),
            "the panel Deselect clears the committed selection"
        );

        window.press("escape", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-more-panel").is_none(),
            "Escape closes the overflow panel"
        );

        window.click("opt-more", cx);
        window.render_frame(cx);
        window.click("canvas-hitbox", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-more-panel").is_none(),
            "a click outside the panel closes it"
        );
    })
    .expect("test window remains open");
}

/// A deferred overflow panel paints after the normal tree, so an open modal
/// must hide it; otherwise it covers the dialog (captured in shots-native/173).
#[gpui_kit::test]
fn a_modal_hides_the_open_overflow_panel(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);
        window.click("opt-more", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-more-panel").is_some(),
            "the overflow panel is open before the dialog"
        );

        content.update(cx, |app, cx| app.open_new_document(cx));
        window.render_frame(cx);
        assert!(
            window.try_find("opt-more-panel").is_none(),
            "the modal must not be covered by the deferred overflow panel"
        );

        content.update(cx, |app, cx| app.close_new_document(cx));
        window.render_frame(cx);
        assert!(
            window.try_find("opt-more-panel").is_none(),
            "the modal cleared the overflow panel instead of restoring it"
        );
    })
    .expect("test window remains open");
}

/// Opening the overflow panel commits a live numeric edit and closes it, so
/// a subsequent menu command cannot leave a stale typed buffer on screen.
#[gpui_kit::test]
fn opening_the_overflow_commits_a_live_numeric_field(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);

        window.click("num-x", cx);
        window.press("1", cx);
        window.press("2", cx);
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .num_field
                .is_some(),
            "the field is mid-edit before the menu opens"
        );

        window.click("opt-more", cx);
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .num_field
                .is_none(),
            "the menu click commits and closes the field"
        );
        assert_eq!(
            move_bar_readout(&content, cx).x,
            12.0,
            "the typed value reached the layer"
        );

        window.click("opt-move-reset", cx);
        window.render_frame(cx);
        assert_eq!(
            move_bar_readout(&content, cx).x,
            0.0,
            "the menu's reset reaches the same layer the field edits"
        );
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .num_field
                .is_none(),
            "no stale edit buffer survives the command"
        );
    })
    .expect("test window remains open");
}

/// A press on the canvas commits and closes an open numeric field.
#[gpui_kit::test]
fn canvas_press_commits_a_live_numeric_field(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);
        let layer_id = {
            let state = content.read(cx).state_for_test();
            let state = state.read(cx);
            let selected_row = state.selected_layer;
            state
                .layers
                .iter()
                .find(|row| row.id == selected_row)
                .and_then(|row| row.core_id.clone())
                .expect("the fixture selects a projected layer")
        };
        window.click("num-x", cx);
        window.press("1", cx);
        window.press("2", cx);
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .num_field
                .is_some(),
            "the field is mid-edit"
        );

        window.click("canvas-hitbox", cx);
        window.render_frame(cx);
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .num_field
                .is_none(),
            "the canvas press commits and closes the field"
        );
        let layer_x = content
            .read(cx)
            .active_content()
            .expect("the fixture document")
            .1
            .layers
            .iter()
            .find(|layer| layer.id == layer_id)
            .map(|layer| layer.transform.x)
            .expect("the edited layer is still in the document");
        assert_eq!(layer_x, 12.0, "the typed value reached the layer");
        content.update(cx, |app, cx| {
            assert!(!app.shortcut_input_blocked(cx), "shortcuts are free again");
        });
    })
    .expect("test window remains open");
}

/// What the Move bar's transform cells are showing: the app's own readout for
/// the layer on screen.
fn move_bar_readout(
    content: &Entity<App>,
    cx: &gpui_kit::App,
) -> crate::state::LayerTransformReadout {
    content
        .read(cx)
        .transform_readout(cx)
        .expect("a layer is on screen")
}

/// The Move bar's transform cells read and edit the layer the canvas is
/// holding: X and R submit, and Escape puts back the value the edit started
/// from.
#[gpui_kit::test]
fn the_move_bar_transform_fields_describe_and_edit_the_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);
        let resting = move_bar_readout(&content, cx);
        assert_eq!(
            (resting.x, resting.y, resting.width, resting.height),
            (0.0, 0.0, 2.0, 1.0),
            "the readout is the fixture's own 2x1 layer, not a painted constant"
        );

        window.click("num-x", cx);
        window.press("4", cx);
        window.press("2", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        let moved = move_bar_readout(&content, cx);
        assert_eq!(moved.x, 42.0, "the X field submits the position");
        assert_eq!(
            (moved.width, moved.height),
            (2.0, 1.0),
            "an X edit leaves the frame size alone"
        );

        window.click("num-y", cx);
        window.render_frame(cx);
        window.press("9", cx);
        window.render_frame(cx);
        assert_eq!(
            move_bar_readout(&content, cx).y,
            0.0,
            "typing digits defers commit until Enter/Blur"
        );
        window.press("escape", cx);
        window.render_frame(cx);
        assert_eq!(
            move_bar_readout(&content, cx).y,
            0.0,
            "Escape restores the value the edit started from"
        );

        window.click("num-r", cx);
        window.press("3", cx);
        window.press("0", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        let turned = move_bar_readout(&content, cx);
        assert_eq!(turned.rotation, 30.0, "the R field submits the rotation");
        assert_eq!(turned.x, 42.0, "a rotation edit leaves the position alone");
    })
    .expect("test window remains open");
}

/// A locked layer keeps its fields disabled: the click opens no
/// edit and the value cannot move.
#[gpui_kit::test]
fn a_locked_layer_keeps_the_move_bar_transform_fields_inert(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Move, 1.0);
        content.update(cx, |app, cx| app.add_empty_layer(cx));
        let core_id = content
            .read(cx)
            .selected_layer_for_cursor(cx)
            .expect("the new layer is selected")
            .1
            .id;
        content.update(cx, |app, cx| app.toggle_layer_locked(core_id, cx));
        window.render_frame(cx);
        assert!(
            move_bar_readout(&content, cx).locked,
            "the readout carries the layer's own lock flag"
        );

        window.click("num-x", cx);
        window.press("4", cx);
        window.press("2", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        assert_eq!(
            move_bar_readout(&content, cx).x,
            0.0,
            "a locked layer answers no transform edit"
        );
    })
    .expect("test window remains open");
}

/// The wide Selection bar mounts its clipboard row inline with a live Copy.
#[gpui_kit::test]
fn wide_selection_bar_mounts_the_clipboard_actions(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app_sized(cx, &directory, 1600.0);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Selection, 1.0);
        super::selection::set_selection(&content, cx, 0.0, 0.0, 1.0, 1.0);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-more").is_none(),
            "the wide bar has no overflow trigger"
        );
        for id in [
            "opt-sel-cut",
            "opt-sel-copy",
            "opt-sel-paste",
            "opt-sel-invert",
            "opt-sel-delete",
            "opt-sel-deselect",
        ] {
            assert!(window.try_find(id).is_some(), "the inline row carries {id}");
        }
        window.click("opt-sel-copy", cx);
        assert!(
            content.read(cx).clipboard_for_test().is_some(),
            "Copy fills the selection clipboard"
        );
    })
    .expect("wide test window remains open");
}

/// A window resize flips the Move bar between the inline group and the
/// overflow trigger in the same live view, not just in fresh mounts: the
/// option bar reads `window.viewport_size()` every render, so the branch must
/// follow the window. Pins both the narrow trip and the return trip.
#[gpui_kit::test]
fn window_resize_flips_the_move_bar_branches(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app_sized(cx, &directory, 1800.0);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-reset").is_some(),
            "1800 px mount renders the inline group"
        );
        assert!(
            window.try_find("opt-more").is_none(),
            "1800 px mount has no overflow trigger"
        );
    })
    .expect("test window remains open");

    // Bar = 1100 - 52 (rail) - 533 (dock) = 515; content 491 < MOVE_MAIN_MIN: overflow.
    cx.simulate_window_resize(
        window.into(),
        gpui_kit::size(gpui_kit::px(1100.), gpui_kit::px(820.)),
    );
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.find("opt-more").visible(),
            "the narrow resize renders the overflow trigger"
        );
        assert!(
            window.try_find("opt-reset").is_none(),
            "the inline Move group stays folded at a 515 px bar"
        );
    })
    .expect("resized window remains open");

    // The return trip: the inline layout comes back.
    cx.simulate_window_resize(
        window.into(),
        gpui_kit::size(gpui_kit::px(1800.), gpui_kit::px(820.)),
    );
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("opt-reset").is_some(),
            "the re-widened resize renders the inline group"
        );
        assert!(
            window.try_find("opt-more").is_none(),
            "the re-widened resize drops the overflow trigger"
        );
    })
    .expect("re-widened window remains open");
}

/// A 1920x1080 physical display at 125% scaling lays out in 1536x864 logical
/// px, the width this app uses for its wide-dock breakpoint. Pins the logical
/// measurement the 125% discussion needs: the harness reports the scale
/// factor and a logical viewport, and at exactly 1536 both dock and bar
/// follow logical pixels (dock 598, content 862 < 880 -> overflow).
#[gpui_kit::test]
fn scale_factor_change_keeps_the_bar_in_logical_pixels(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app_sized(cx, &directory, 1536.0);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Crop, 1.0);
        window.render_frame(cx);
        assert!(
            window.find("opt-more").visible(),
            "1536 logical px (1080p at 125%) keeps Classic Crop in the overflow"
        );
        assert!(window.viewport_size().width == gpui_kit::px(1536.0));
    })
    .expect("1536 px mount remains open");

    cx.simulate_window_scale_factor_change(window.into(), 1.25);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(
            (window.scale_factor() - 1.25).abs() < f32::EPSILON,
            "the harness reports the changed scale factor"
        );
        assert_eq!(
            window.viewport_size().width,
            gpui_kit::px(1536.0),
            "the viewport stays logical px when the scale factor changes"
        );
        assert!(
            window.find("opt-more").visible(),
            "the overflow branch survives a scale-factor change at the same logical width"
        );
    })
    .expect("scaled window remains open");
}

/// The six inline selection actions are icon-only, so each carries a tooltip.
#[gpui_kit::test]
fn selection_inline_actions_carry_tooltips(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app_sized(cx, &directory, 1800.0);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 200, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Selection, 1.0);
        super::selection::set_selection(&content, cx, 10.0, 10.0, 100.0, 100.0);
        window.render_frame(cx);
    })
    .expect("test window remains open");
    for id in [
        "opt-sel-cut",
        "opt-sel-copy",
        "opt-sel-paste",
        "opt-sel-invert",
        "opt-sel-delete",
        "opt-sel-deselect",
    ] {
        cx.update_window(window.into(), |_, window, _cx| {
            assert!(
                window.try_find(id).is_some(),
                "{id} is inline at the wide layout"
            );
            assert!(
                window.try_find(format!("{id}-hover")).is_some(),
                "{id} is wrapped in its tooltip host"
            );
        })
        .expect("test window remains open");
    }
    cx.update_window(window.into(), |_, window, cx| {
        window.hover("opt-sel-cut", cx);
        window.render_frame(cx);
    })
    .expect("test window remains open");
    settle_tooltip(cx, window, |window, _cx| {
        assert!(
            window.try_find("opt-sel-cut-tooltip").is_some(),
            "hovering an inline action shows its tooltip"
        );
    });
}

#[gpui_kit::test]
fn text_font_family_select_lists_families_and_updates_the_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        create_typed_text_layer(window, &content, cx);
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);

        window.click("opt-font-family", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("font-picker-search").is_some(),
            "the picker opens its search header"
        );
        let families = crate::app::text::font_families();
        let family = families
            .first()
            .expect("the database lists a family")
            .clone();
        window.click("font-picker-row-0", cx);
        window.render_frame(cx);

        let state = content.read(cx).state_for_test().read(cx);
        assert_eq!(state.text_font_family, family, "the draw default follows");
        assert_eq!(
            state.selected_text_font_family.as_deref(),
            Some(family.as_str()),
            "the projection carries the committed layer's family"
        );
        assert_eq!(state.open_select, None, "choosing closes the dropdown");
        assert_eq!(
            state.recent_fonts.first(),
            Some(&family),
            "the committed family tops the Recent list"
        );
    })
    .expect("test window remains open");
}

/// The shared font picker filters by search, previews on arrows and commits once on Enter.
#[gpui_kit::test]
fn font_picker_filters_navigates_and_commits(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        create_typed_text_layer(window, &content, cx);
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        let families = crate::app::text::font_families().to_vec();
        let history_before = history_cursor(&content, cx);

        window.click("opt-font-family", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("font-picker-search").is_some(),
            "the picker opens its search header"
        );

        for character in ["z", "z", "z", "q"] {
            window.press(character, cx);
        }
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).font_search,
            "zzzq"
        );
        assert!(
            window.try_find("font-picker-empty").is_some(),
            "no family matches the query"
        );
        for _ in 0..4 {
            window.press("backspace", cx);
        }
        window.render_frame(cx);
        assert!(
            window.try_find("font-picker-row-0").is_some(),
            "clearing the query restores the list"
        );

        window.press("down", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).font_cursor,
            1,
            "the arrow keys move the highlight"
        );
        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .font_preview
                .as_deref(),
            families.get(1).map(String::as_str),
            "the highlight previews its family"
        );
        assert_eq!(
            history_cursor(&content, cx),
            history_before,
            "the preview writes no history"
        );

        window.press("enter", cx);
        window.render_frame(cx);
        let state = content.read(cx).state_for_test();
        let state = state.read(cx);
        assert_eq!(state.text_font_family, families[1], "Enter commits once");
        assert_eq!(state.open_select, None, "committing closes the picker");
        assert_eq!(state.font_preview, None, "the preview clears on commit");
        assert_eq!(
            state.recent_fonts.first(),
            Some(&families[1]),
            "the committed family tops Recent"
        );
        assert_eq!(
            history_cursor(&content, cx),
            history_before + 1,
            "the commit is one history entry"
        );
    })
    .expect("test window remains open");
}

/// Escape restores the committed font and closes the picker.
#[gpui_kit::test]
fn font_picker_escape_reverts_the_preview(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        create_typed_text_layer(window, &content, cx);
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        let before = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .text_font_family
            .clone();

        window.click("opt-font-family", cx);
        window.render_frame(cx);
        window.press("down", cx);
        window.render_frame(cx);
        let debug = {
            let state = content.read(cx).state_for_test();
            let state = state.read(cx);
            (
                state.open_select,
                state.font_cursor,
                state.font_search.clone(),
                state.font_preview.clone(),
            )
        };
        assert!(debug.3.is_some(), "the arrow previews a family: {debug:?}");
        window.press("escape", cx);
        window.render_frame(cx);
        let state = content.read(cx).state_for_test();
        let state = state.read(cx);
        assert_eq!(state.font_preview, None, "Escape reverts the preview");
        assert_eq!(state.open_select, None, "Escape closes the picker");
        assert_eq!(state.text_font_family, before, "the font is unchanged");
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn font_picker_search_uses_text_edit_buffer_selection_and_clipboard(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        create_typed_text_layer(window, &content, cx);
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        window.click("opt-font-family", cx);
        window.render_frame(cx);

        for key in ["i", "n", "t", "e", "r"] {
            window.press(key, cx);
        }
        window.render_frame(cx);
        {
            let state = content.read(cx).state_for_test().read(cx);
            assert_eq!(state.font_search.as_str(), "inter");
            assert_eq!(state.font_search.caret, 5);
        }

        // Home, Shift+Right selects "i", Ctrl+C copies, Backspace removes it.
        window.press("home", cx);
        window.press("shift-right", cx);
        window.press("ctrl-c", cx);
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some("i".to_string())
        );
        window.press("backspace", cx);
        window.render_frame(cx);
        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .font_search
                .as_str(),
            "nter"
        );

        // Ctrl+A + Ctrl+V replaces whole search buffer.
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("Mono".to_string()));
        window.press("ctrl-a", cx);
        window.press("ctrl-v", cx);
        window.render_frame(cx);
        assert_eq!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .font_search
                .as_str(),
            "Mono"
        );

        // Escape still closes the picker cleanly.
        window.press("escape", cx);
        window.render_frame(cx);
        assert_eq!(content.read(cx).state_for_test().read(cx).open_select, None);
    })
    .expect("test window remains open");
}

/// The star pins a family into Favorites; the section caption appears.
#[gpui_kit::test]
fn font_picker_star_pins_a_favorite(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        let first = crate::app::text::font_families()
            .first()
            .cloned()
            .expect("the database lists a family");
        window.click("opt-font-family", cx);
        window.render_frame(cx);
        window.click("font-picker-fav-0", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).favorite_fonts,
            vec![first],
            "the star pins the row's family"
        );
        window.click("font-picker-filter-favorites", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("font-picker-row-0").is_some(),
            "the favorites filter keeps the pinned row"
        );
        assert!(
            window.try_find("font-picker-row-1").is_none(),
            "the favorites filter hides every other row"
        );
        window.click("font-picker-filter-all", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("font-picker-row-1").is_some(),
            "the All filter restores the full list"
        );
    })
    .expect("test window remains open");
}

/// The Shape Fill popover dismisses on Escape and on an outside click.
#[gpui_kit::test]
fn shape_fill_popover_dismisses_on_escape_and_outside_click(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Shape, 1.0);
        window.render_frame(cx);
        window.click("opt-fill-popover", cx);
        window.render_frame(cx);
        assert!(
            content.read(cx).state_for_test().read(cx).fill_popover_open,
            "the trigger opens the fill popover"
        );
        assert!(window.try_find("opt-fill-mode").is_some());
        window.press("escape", cx);
        window.render_frame(cx);
        assert!(
            !content.read(cx).state_for_test().read(cx).fill_popover_open,
            "Escape closes the fill popover"
        );

        window.click("opt-fill-popover", cx);
        window.render_frame(cx);
        assert!(window.try_find("opt-fill-mode").is_some());
        window.click("canvas-hitbox", cx);
        window.render_frame(cx);
        assert!(
            !content.read(cx).state_for_test().read(cx).fill_popover_open,
            "a canvas click closes the fill popover"
        );
    })
    .expect("test window remains open");
}

/// The overflow panel flips inside the canvas column instead of covering Properties.
#[gpui_kit::test]
fn more_panel_stays_inside_the_canvas_column(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app_sized(cx, &directory, 1536.0);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Crop, 1.0);
        window.render_frame(cx);
        window.click("opt-more", cx);
        window.render_frame(cx);
        let panel = window.find("opt-more-panel").bounds();
        let bar = window.find("option-bar-root").bounds();
        assert!(
            panel.origin.x + panel.size.width <= bar.origin.x + bar.size.width,
            "the panel stays inside the canvas column: {panel:?} in {bar:?}"
        );
    })
    .expect("test window remains open");
}

/// Every inline control ends inside its row at the real viewports.
#[gpui_kit::test]
fn inline_controls_fit_the_bar_at_the_real_viewports(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let cases: [(ToolId, &[&str]); 5] = [
        (
            ToolId::Text,
            &[
                "opt-font-family",
                "opt-text-size",
                "opt-weight",
                "opt-italic",
                "opt-underline",
                "opt-text-color",
                "opt-text-stroke",
                "opt-box-mode",
            ],
        ),
        (
            ToolId::Brush,
            &[
                "opt-brush-size",
                "opt-brush-hardness",
                "opt-brush-opacity",
                "opt-brush-flow",
                "opt-brush-smoothing",
                "opt-brush-preset",
            ],
        ),
        (
            ToolId::Eraser,
            &[
                "opt-brush-size",
                "opt-brush-hardness",
                "opt-brush-opacity",
                "opt-brush-flow",
                "opt-brush-smoothing",
                "opt-brush-preset",
            ],
        ),
        (
            ToolId::Selection,
            &[
                "opt-select-shape",
                "sel-x",
                "sel-y",
                "sel-w",
                "sel-h",
                "sel-r",
            ],
        ),
        (
            ToolId::Crop,
            &[
                "crop-ratio",
                "opt-crop-delete",
                "opt-crop-fill",
                "opt-crop-use-bg",
            ],
        ),
    ];
    for viewport in [1366.0, 1536.0] {
        for (tool, ids) in cases {
            let (window, content, _source) = mount_fixture_app_sized(cx, &directory, viewport);
            cx.update_window(window.into(), |_, window, cx| {
                set_tool(&content, cx, tool, 1.0);
                window.render_frame(cx);
                let row = window
                    .find(format!("option-bar-{}", tool_slug(tool)))
                    .bounds();
                let right = row.origin.x + row.size.width;
                for id in ids {
                    let Some(snapshot) = window.try_find(*id) else {
                        continue;
                    };
                    let bounds = snapshot.bounds();
                    assert!(
                        bounds.origin.x + bounds.size.width <= right,
                        "{id} clips at {viewport}px: {bounds:?} past {row:?}"
                    );
                }
            })
            .expect("test window remains open");
        }
    }
}

fn tool_slug(tool: ToolId) -> &'static str {
    match tool {
        ToolId::Move => "move",
        ToolId::Selection => "selection",
        ToolId::Crop => "crop",
        ToolId::Eyedropper => "eyedropper",
        ToolId::Brush => "brush",
        ToolId::Eraser => "eraser",
        ToolId::PaintBucket => "paint-bucket",
        ToolId::Gradient => "gradient",
        ToolId::Shape => "shape",
        ToolId::Text => "text",
    }
}
