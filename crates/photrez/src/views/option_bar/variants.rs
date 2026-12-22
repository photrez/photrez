use super::*;
use crate::app::tool_settings::ToolFlag;
use gpui_kit::TestSupportExt;
use photrez_core::document::layer_params::ShapeKind;
use rust_i18n::t;

mod brush;
mod crop;
mod paint_tools;
mod shape;
mod text;

use brush::*;
#[cfg(test)]
pub use crop::crop_params;
use crop::*;
use paint_tools::*;
use shape::*;
use text::*;

pub(crate) fn editing_value(
    session: Option<&crate::state::NumFieldSession>,
    id: &'static str,
) -> Option<String> {
    session
        .filter(|field| field.id == id)
        .map(|field| field.buffer.clone())
}

pub(super) fn fade_in_row(
    state: &gpui_kit::Entity<AppState>,
    active_tool: &ToolId,
    committed_selection: Option<photrez_core::document::content::SelectionState>,
    has_copyable_selection: bool,
    has_selection_clipboard: bool,
    readout: Option<crate::state::LayerTransformReadout>,
    cx: &Context<crate::app::App>,
) -> (impl IntoElement, Option<Div>) {
    // The row clips its own overflow so a trailing sibling control stays reachable at every width.
    let mut more: Option<Div> = None;
    let row = h_flex()
        .items_center()
        .gap(px(GAP))
        .flex_shrink(1.0)
        .min_w(px(0.0))
        .overflow_hidden();
    let row = match active_tool {
        ToolId::Move => move_items(state, row, readout, cx, &mut more),
        ToolId::Selection => selection_items(
            state,
            row,
            committed_selection,
            has_copyable_selection,
            has_selection_clipboard,
            cx,
            &mut more,
        ),
        ToolId::Crop => crop_items(state, row, cx, &mut more),
        ToolId::Brush => brush_items(state, row, false, cx, &mut more),
        ToolId::Eraser => brush_items(state, row, true, cx, &mut more),
        ToolId::Eyedropper => eyedropper_items(state, row, cx, &mut more),
        ToolId::PaintBucket => paint_bucket_items(state, row, cx, &mut more),
        ToolId::Gradient => gradient_items(state, row, cx, &mut more),
        ToolId::Shape => shape_items(state, row, cx, &mut more),
        ToolId::Text => text_items(state, row, cx, &mut more),
    };
    (
        row.id(match active_tool {
            ToolId::Move => "option-bar-move",
            ToolId::Selection => "option-bar-selection",
            ToolId::Crop => "option-bar-crop",
            ToolId::Eyedropper => "option-bar-eyedropper",
            ToolId::Brush => "option-bar-brush",
            ToolId::Eraser => "option-bar-eraser",
            ToolId::PaintBucket => "option-bar-paint-bucket",
            ToolId::Gradient => "option-bar-gradient",
            ToolId::Shape => "option-bar-shape",
            ToolId::Text => "option-bar-text",
        })
        .test_support(),
        more,
    )
}
/// The transform cells read the layer the canvas holds, the same one the frame, align and Reset act on.
fn move_items(
    state: &gpui_kit::Entity<AppState>,
    row: Div,
    readout: Option<crate::state::LayerTransformReadout>,
    cx: &Context<crate::app::App>,
    more: &mut Option<Div>,
) -> Div {
    let (snap_focus, auto_select_focus, transform_focus, more_open) = {
        let s = state.read(cx);
        (
            s.focus.move_snap.clone(),
            s.focus.move_auto_select.clone(),
            s.focus.move_transform.clone(),
            s.more_open,
        )
    };
    let editing = |id: &'static str| editing_value(state.read(cx).num_field.as_ref(), id);
    let num_focus = |id: &'static str| state.read(cx).num_field_focus_for(id);
    let gates = MoveGates::read(state.read(cx), readout);
    let row = row
        .child(tool_pill(
            icons::with_stroke(icons::CURSOR, STROKE_PILL),
            String::from(t!(PILL_LABEL_MOVE_KEY)),
        ))
        .child(divider())
        .child(tooltip(
            state,
            "opt-auto-select",
            String::from(t!("tools.options.autoSelectTip")),
            None,
            cx,
            option_checkbox_action(
                "opt-auto-select",
                String::from(t!("tools.options.autoSelect")),
                state.read(cx).move_auto_select,
                auto_select_focus,
                cx,
                |app, cx| app.toggle_move_auto_select(cx),
            ),
        ))
        .child(tooltip(
            state,
            "opt-snap",
            String::from(t!("tools.options.snapTip")),
            None,
            cx,
            option_checkbox_action(
                "opt-snap",
                String::from(t!("tools.options.snap")),
                state.read(cx).snap_enabled,
                snap_focus,
                cx,
                |app, cx| app.toggle_snap(cx),
            ),
        ))
        .child(divider())
        .child(tooltip(
            state,
            "opt-transform",
            String::from(t!("tools.options.transformControlsTip")),
            None,
            cx,
            option_checkbox_action(
                "opt-transform",
                String::from(t!("properties.transform")),
                state.read(cx).show_transform_controls,
                transform_focus,
                cx,
                |app, cx| app.toggle_transform_controls(cx),
            ),
        ))
        .child(divider())
        .child(position_group(readout, &editing, &num_focus, cx))
        // The read-only W/H pair shrinks first so the editable R stays reachable.
        .child(
            div()
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .overflow_hidden()
                .child(size_group(readout)),
        )
        .child(transform_cell(
            "num-r",
            "R", // i18n-exempt: technical token (field label glyph)
            FIELD_W_R,
            readout.map(|readout| readout.rotation),
            !gates.rotation,
            "\u{b0}", // i18n-exempt: technical token (field label glyph)
            editing("num-r"),
            num_focus("num-r"),
            cx,
        ))
        .when(show_main_controls(), |el| {
            el.child(main_controls(
                gates.align,
                gates.align,
                gates.flip,
                gates.reset,
                cx,
            ))
        });
    if show_more_dropdown() {
        *more = Some(move_more_dropdown(state, more_open, gates, cx));
    }
    row
}

/// Which Move-bar groups answer an edit for the selected layer.
#[derive(Clone, Copy)]
struct MoveGates {
    rotation: bool,
    flip: bool,
    align: bool,
    reset: bool,
}

impl MoveGates {
    fn read(state: &AppState, readout: Option<crate::state::LayerTransformReadout>) -> Self {
        let align = selection_can_align(state);
        let Some(readout) = readout else {
            return Self {
                rotation: false,
                flip: false,
                align,
                reset: false,
            };
        };
        let blocked = readout.locked
            || readout.background
            || (readout.lock_position && (readout.x != 0.0 || readout.y != 0.0))
            || (readout.lock_rotation && readout.rotation != 0.0);
        let changed = readout.x != 0.0
            || readout.y != 0.0
            || readout.rotation != 0.0
            || readout.scale_x != 1.0
            || readout.scale_y != 1.0
            || readout.flipped;
        Self {
            rotation: readout.editable('r'),
            flip: !readout.locked && !readout.background,
            align,
            reset: !blocked && changed,
        }
    }
}

/// Whether any selected layer may take an align edit (locked members are skipped).
fn selection_can_align(state: &AppState) -> bool {
    state.selected_layers.iter().any(|id| {
        state
            .layers
            .iter()
            .position(|row| row.id == *id)
            .and_then(|index| state.layer_flags.get(index))
            .is_some_and(|flags| !flags.locked && !flags.is_background && !flags.lock_position)
    })
}

/// Move overflow body: Align, Flip and Reset Transform, folded below 880 px; a locked selection dims to inert.
fn move_more_dropdown(
    state: &gpui_kit::Entity<AppState>,
    open: bool,
    gates: MoveGates,
    cx: &Context<crate::app::App>,
) -> Div {
    let align_section = overflow_section(
        overflow_caption(&String::from(t!("properties.align"))),
        overflow_group_row()
            .child(overflow_icon_button(
                "opt-move-align-left",
                icons::ALIGN_LEFT,
                gates.align,
                cx,
                align_clicked(0),
            ))
            .child(overflow_icon_button(
                "opt-move-align-center-h",
                icons::ALIGN_H,
                gates.align,
                cx,
                align_clicked(1),
            ))
            .child(overflow_icon_button(
                "opt-move-align-right",
                icons::ALIGN_RIGHT,
                gates.align,
                cx,
                align_clicked(2),
            ))
            .child(overflow_icon_button(
                "opt-move-align-top",
                icons::ALIGN_TOP,
                gates.align,
                cx,
                align_clicked(3),
            ))
            .child(overflow_icon_button(
                "opt-move-align-center-v",
                icons::ALIGN_V,
                gates.align,
                cx,
                align_clicked(4),
            ))
            .child(overflow_icon_button(
                "opt-move-align-bottom",
                icons::ALIGN_BOTTOM,
                gates.align,
                cx,
                align_clicked(5),
            )),
    );
    let flip_section = overflow_section(
        overflow_caption(&String::from(t!("properties.flip"))),
        overflow_group_row()
            .child(overflow_icon_button(
                "opt-move-flip-h",
                icons::FLIP_H,
                gates.flip,
                cx,
                flip_clicked(true),
            ))
            .child(overflow_icon_button(
                "opt-move-flip-v",
                icons::FLIP_V,
                gates.flip,
                cx,
                flip_clicked(false),
            )),
    );
    let body = gpui_kit::base::v_flex()
        .gap(px(ITEM_GAP))
        .child(align_section)
        .child(flip_section)
        .child(overflow_divider())
        .child(overflow_action_button(
            "opt-move-reset",
            String::from(t!("properties.resetTransform")),
            None,
            gates.reset,
            true,
            cx,
            reset_transform_clicked,
        ));
    more_dropdown_overflow(open, state, cx, body)
}

fn overflow_section(caption: Div, body: impl IntoElement) -> Div {
    gpui_kit::base::v_flex()
        .gap(px(ITEM_GAP))
        .child(caption)
        .child(body)
}

pub(super) fn selection_field_value(value: f64) -> String {
    let rounded = format!("{value:.2}");
    let trimmed = rounded.trim_end_matches('0').trim_end_matches('.');
    trimmed.to_string()
}

/// The pill names the marquee shape the next drag draws.
pub(super) fn selection_pill_key(elliptical: bool) -> &'static str {
    if elliptical {
        "tools.ellipseSelect"
    } else {
        "tools.rectSelect"
    }
}

/// Without a committed selection every field is disabled (40% opacity, inert, "0").
fn selection_items(
    state: &gpui_kit::Entity<AppState>,
    row: Div,
    committed: Option<photrez_core::document::content::SelectionState>,
    has_copyable_selection: bool,
    has_selection_clipboard: bool,
    cx: &Context<crate::app::App>,
    more: &mut Option<Div>,
) -> Div {
    let (shape, more_open) = {
        let s = state.read(cx);
        (s.selection_shape, s.more_open)
    };
    let elliptical = shape == crate::state::SelectionShape::Ellipse;
    let editing = |id: &'static str| editing_value(state.read(cx).num_field.as_ref(), id);
    let focus = |id: &'static str| state.read(cx).num_field_focus_for(id);
    let field =
        |id: &'static str, label: &'static str, width: f32, value: f64, suffix: &'static str| {
            selection_field(
                id,
                label,
                width,
                selection_field_value(value),
                suffix,
                editing(id),
                focus(id),
                cx,
            )
        };
    let pill_label = selection_pill_key(elliptical);
    let row = row
        .child(tool_pill(
            icons::with_stroke(
                if elliptical {
                    icons::CIRCLE_DASHED
                } else {
                    icons::SQUARE_DASHED
                },
                STROKE_PILL,
            ),
            String::from(t!(pill_label)),
        ))
        .child(divider())
        .child(
            div()
                .id("opt-select-shape")
                .test_support()
                .flex_shrink_0()
                .child(bar_segmented(vec![
                    tooltip(
                        state,
                        "opt-select-rect",
                        String::from(t!("tools.rectSelect")),
                        None,
                        cx,
                        bar_segment(
                            "opt-select-rect",
                            None,
                            Some(icons::SQUARE_DASHED),
                            !elliptical,
                            cx,
                            |app, cx| {
                                app.set_selection_shape(crate::state::SelectionShape::Rect, cx);
                            },
                        ),
                    )
                    .into_any_element(),
                    tooltip(
                        state,
                        "opt-select-ellipse",
                        String::from(t!("tools.ellipseSelect")),
                        None,
                        cx,
                        bar_segment(
                            "opt-select-ellipse",
                            None,
                            Some(icons::CIRCLE_DASHED),
                            elliptical,
                            cx,
                            |app, cx| {
                                app.set_selection_shape(crate::state::SelectionShape::Ellipse, cx);
                            },
                        ),
                    )
                    .into_any_element(),
                ])),
        )
        .child(divider())
        .when(show_group_labels_960(), |el| {
            el.child(caps_label(&String::from(t!("properties.position"))))
        })
        .when_some(committed.as_ref(), |el, selection| {
            el.child(field_pair(
                field("sel-x", "X", FIELD_W_XY, selection.x, "px"),
                field("sel-y", "Y", FIELD_W_XY, selection.y, "px"),
            ))
        })
        .when(committed.is_none(), |el| {
            el.child(field_pair(
                dimmed(editable_field("sel-x", "X", FIELD_W_XY, "0", "px")), // i18n-exempt: technical token (field label glyph)
                dimmed(editable_field("sel-y", "Y", FIELD_W_XY, "0", "px")), // i18n-exempt: technical token (field label glyph)
            ))
        })
        .child(divider())
        .when(show_group_labels_960(), |el| {
            el.child(caps_label(&String::from(t!("tools.options.size"))))
        })
        .when_some(committed.as_ref(), |el, selection| {
            el.child(field_pair(
                field("sel-w", "W", FIELD_W_XY, selection.width, "px"),
                field("sel-h", "H", FIELD_W_XY, selection.height, "px"),
            ))
        })
        .when(committed.is_none(), |el| {
            el.child(field_pair(
                dimmed(editable_field("sel-w", "W", FIELD_W_XY, "0", "px")), // i18n-exempt: technical token (field label glyph)
                dimmed(editable_field("sel-h", "H", FIELD_W_XY, "0", "px")), // i18n-exempt: technical token (field label glyph)
            ))
        })
        .child(divider())
        .when(show_group_labels_960(), |el| {
            el.child(caps_label(&String::from(t!("properties.rotation"))))
        })
        .when_some(committed.as_ref(), |el, selection| {
            el.child(field("sel-r", "R", FIELD_W_R, selection.angle, "\u{b0}"))
        })
        .when(committed.is_none(), |el| {
            el.child(dimmed(editable_field(
                "sel-r", "R", FIELD_W_R, "0", "\u{b0}",
            ))) // i18n-exempt: technical token (field label glyph)
        })
        .when(show_main_controls(), |el| {
            el.child(divider()).child(selection_inline_actions(
                state,
                has_copyable_selection,
                has_selection_clipboard,
                committed.is_some(),
                cx,
            ))
        });
    if show_more_dropdown() {
        *more = Some(selection_more_dropdown(
            state,
            more_open,
            committed.is_some(),
            has_copyable_selection,
            has_selection_clipboard,
            cx,
        ));
    }
    row
}

/// The inline clipboard row at >=880 px, gated like the overflow rows.
fn selection_inline_actions(
    state: &gpui_kit::Entity<AppState>,
    has_copyable_selection: bool,
    has_selection_clipboard: bool,
    has_selection: bool,
    cx: &Context<crate::app::App>,
) -> Div {
    use crate::app::{
        CopySelectionAction, CutSelectionAction, DeselectAction, InvertSelectionAction,
        PasteSelectionAction,
    };
    h_flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(ITEM_GAP))
        .child(tooltip(
            state,
            "opt-sel-cut",
            String::from(t!("menus.items.cut")),
            Some("Ctrl+X"),
            cx,
            overflow_icon_button(
                "opt-sel-cut",
                icons::SLICE,
                has_copyable_selection,
                cx,
                |app, cx| app.cut_selection_action(&CutSelectionAction, cx),
            ),
        ))
        .child(tooltip(
            state,
            "opt-sel-copy",
            String::from(t!("menus.items.copy")),
            Some("Ctrl+C"),
            cx,
            overflow_icon_button(
                "opt-sel-copy",
                icons::COPY,
                has_copyable_selection,
                cx,
                |app, cx| app.copy_selection_action(&CopySelectionAction, cx),
            ),
        ))
        .child(tooltip(
            state,
            "opt-sel-paste",
            String::from(t!("menus.items.paste")),
            Some("Ctrl+V"),
            cx,
            overflow_icon_button(
                "opt-sel-paste",
                icons::SQUARE_DASHED,
                has_selection_clipboard,
                cx,
                |app, cx| app.paste_selection_action(&PasteSelectionAction, cx),
            ),
        ))
        .child(tooltip(
            state,
            "opt-sel-invert",
            String::from(t!("menus.items.invertSelection")),
            Some("Ctrl+Shift+I"),
            cx,
            overflow_icon_button(
                "opt-sel-invert",
                icons::FLIP_H,
                has_selection,
                cx,
                |app, cx| app.invert_selection_action(&InvertSelectionAction, cx),
            ),
        ))
        .child(tooltip(
            state,
            "opt-sel-delete",
            String::from(t!("tools.options.deleteSelection")),
            Some("Delete"),
            cx,
            overflow_icon_button(
                "opt-sel-delete",
                icons::TRASH,
                has_selection,
                cx,
                delete_selection_clicked,
            ),
        ))
        .child(tooltip(
            state,
            "opt-sel-deselect",
            String::from(t!("menus.items.deselect")),
            Some("Ctrl+D"),
            cx,
            overflow_icon_button(
                "opt-sel-deselect",
                icons::X,
                has_selection,
                cx,
                |app, cx| app.deselect_action(&DeselectAction, cx),
            ),
        ))
}

fn delete_selection_clicked(app: &mut crate::app::App, cx: &mut Context<crate::app::App>) {
    match app.delete_selection(cx) {
        Ok(()) => app.set_status_error(None, cx),
        Err(error) => app.set_status_error(Some(error), cx),
    }
}

/// Clipboard grid, folded at narrow widths, inert without a selection.
/// The Transform toggle is absent: its action type is private to `app::selection`.
fn selection_more_dropdown(
    state: &gpui_kit::Entity<AppState>,
    open: bool,
    has_selection: bool,
    has_copyable_selection: bool,
    has_selection_clipboard: bool,
    cx: &Context<crate::app::App>,
) -> Div {
    use crate::app::{
        CopySelectionAction, CutSelectionAction, DeselectAction, InvertSelectionAction,
        PasteSelectionAction,
    };
    // One cell of the two-column grid: flex_1 shares the row, w_full would overflow it.
    fn cell(button: impl IntoElement) -> Div {
        div().flex_1().min_w(px(0.0)).child(button)
    }
    let grid = gpui_kit::base::v_flex()
        .w(px(228.0))
        .gap(px(ITEM_GAP))
        .child(
            h_flex()
                .gap(px(ITEM_GAP))
                .child(cell(overflow_action_button(
                    "opt-sel-cut",
                    String::from(t!("menus.items.cut")),
                    Some(icons::SLICE),
                    has_copyable_selection,
                    true,
                    cx,
                    |app, cx| app.cut_selection_action(&CutSelectionAction, cx),
                )))
                .child(cell(overflow_action_button(
                    "opt-sel-copy",
                    String::from(t!("menus.items.copy")),
                    Some(icons::COPY),
                    has_copyable_selection,
                    true,
                    cx,
                    |app, cx| app.copy_selection_action(&CopySelectionAction, cx),
                ))),
        )
        .child(
            h_flex()
                .gap(px(ITEM_GAP))
                .child(cell(overflow_action_button(
                    "opt-sel-paste",
                    String::from(t!("menus.items.paste")),
                    Some(icons::SQUARE_DASHED),
                    has_selection_clipboard,
                    true,
                    cx,
                    |app, cx| app.paste_selection_action(&PasteSelectionAction, cx),
                )))
                .child(cell(overflow_action_button(
                    "opt-sel-invert",
                    String::from(t!("menus.items.invertSelection")),
                    Some(icons::FLIP_H),
                    has_selection,
                    true,
                    cx,
                    |app, cx| app.invert_selection_action(&InvertSelectionAction, cx),
                ))),
        )
        .child(
            h_flex()
                .gap(px(ITEM_GAP))
                .child(cell(overflow_action_button(
                    "opt-sel-delete",
                    String::from(t!("tools.options.deleteSelection")),
                    Some(icons::TRASH),
                    has_selection,
                    true,
                    cx,
                    delete_selection_clicked,
                )))
                .child(cell(overflow_action_button(
                    "opt-sel-deselect",
                    String::from(t!("menus.items.deselect")),
                    Some(icons::X),
                    has_selection,
                    true,
                    cx,
                    |app, cx| app.deselect_action(&DeselectAction, cx),
                ))),
        );
    let body = gpui_kit::base::v_flex()
        .gap(px(ITEM_GAP))
        .child(overflow_caption(&String::from(t!(
            "tools.options.moreOptions"
        ))))
        .child(grid);
    more_dropdown_overflow(open, state, cx, body)
}
